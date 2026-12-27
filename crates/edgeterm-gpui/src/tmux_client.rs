//! tmux control-mode command client.
//!
//! Ported from `src/tmuxClient.ts`: commands are serialized, unsolicited
//! notifications never consume a reply, and pane payload stays arbitrary
//! bytes instead of going through a string.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use parking_lot::Mutex;
use tokio::sync::oneshot;

use edgeterm_core::app::runtime;

use crate::tmux_protocol::tmux_bytes;
use crate::xmodem::BoxFuture;

pub type TmuxSend = Arc<dyn Fn(String) -> BoxFuture<'static, Result<(), String>> + Send + Sync>;
pub type TmuxOutput = Arc<dyn Fn(String, Vec<u8>) + Send + Sync>;
pub type TmuxNotify = Arc<dyn Fn(String) + Send + Sync>;
pub type TmuxFailure = Arc<dyn Fn(String) + Send + Sync>;
pub type TmuxCompleted = Arc<dyn Fn(&Vec<Vec<Vec<u8>>>) -> Result<(), String> + Send + Sync>;

type BatchResult = Result<Vec<Vec<Vec<u8>>>, String>;

struct Request {
    commands: Vec<String>,
    results: Vec<Vec<Vec<u8>>>,
    respond: oneshot::Sender<BatchResult>,
    completed: Option<TmuxCompleted>,
}

struct Block {
    guard: String,
    ours: bool,
    lines: Vec<Vec<u8>>,
    bytes: usize,
}

struct State {
    queue: VecDeque<Request>,
    current: Option<Request>,
    block: Option<Block>,
    stopped: bool,
    timer_gen: u64,
}

enum Action {
    Output(String, Vec<u8>),
    Notify(String),
    Complete {
        respond: oneshot::Sender<BatchResult>,
        completed: Option<TmuxCompleted>,
        results: Vec<Vec<Vec<u8>>>,
    },
    Reject(oneshot::Sender<BatchResult>, String),
    Fail(String),
    Pump,
}

#[derive(Clone)]
pub struct TmuxClient {
    send: TmuxSend,
    output: TmuxOutput,
    notify: TmuxNotify,
    failure: TmuxFailure,
    state: Arc<Mutex<State>>,
}

impl TmuxClient {
    pub fn new(
        send: TmuxSend,
        output: TmuxOutput,
        notify: TmuxNotify,
        failure: TmuxFailure,
    ) -> Self {
        Self {
            send,
            output,
            notify,
            failure,
            state: Arc::new(Mutex::new(State {
                queue: VecDeque::new(),
                current: None,
                block: None,
                stopped: false,
                timer_gen: 0,
            })),
        }
    }

    pub fn request(&self, command: &str) -> BoxFuture<'static, Result<Vec<Vec<u8>>, String>> {
        let fut = self.batch(vec![command.to_string()], None);
        Box::pin(async move {
            let mut groups = fut.await?;
            Ok(groups.pop().unwrap_or_default())
        })
    }

    /// One command list runs without pane I/O between its snapshots/mode query.
    pub fn batch(
        &self,
        commands: Vec<String>,
        completed: Option<TmuxCompleted>,
    ) -> BoxFuture<'static, BatchResult> {
        let (respond, receiver) = oneshot::channel();
        {
            let mut state = self.state.lock();
            if state.stopped {
                return ready_err("tmux is disconnected");
            }
            if commands.is_empty() || commands.iter().any(|c| c.contains(['\r', '\n'])) {
                return ready_err("Invalid tmux command");
            }
            if state.queue.len() >= 256 {
                return ready_err("tmux input queue is full");
            }
            state.queue.push_back(Request {
                commands,
                results: Vec::new(),
                respond,
                completed,
            });
        }
        self.pump();
        Box::pin(async move {
            receiver
                .await
                .unwrap_or_else(|_| Err("tmux is disconnected".to_string()))
        })
    }

    fn pump(&self) {
        let line = {
            let mut state = self.state.lock();
            if state.current.is_some() || state.stopped {
                return;
            }
            let Some(request) = state.queue.pop_front() else {
                return;
            };
            let line = format!("{}\n", request.commands.join(" ; "));
            state.current = Some(request);
            state.timer_gen += 1;
            let generation = state.timer_gen;
            let client = self.clone();
            runtime().spawn(async move {
                tokio::time::sleep(Duration::from_secs(15)).await;
                client.timeout_request(generation, "tmux did not answer within 15 seconds.");
            });
            line
        };
        let future = (self.send)(line);
        let client = self.clone();
        runtime().spawn(async move {
            if let Err(error) = future.await {
                client.fail(error);
            }
        });
    }

    fn timeout_request(&self, generation: u64, message: &str) {
        let should_fail = {
            let state = self.state.lock();
            !state.stopped && state.current.is_some() && state.timer_gen == generation
        };
        if should_fail {
            self.fail(message.to_string());
        }
    }

    pub fn line(&self, bytes: &[u8]) {
        let mut actions = Vec::new();
        {
            let mut state = self.state.lock();
            if state.stopped {
                return;
            }
            let header_len = bytes.len().min(160);
            let header = String::from_utf8_lossy(&bytes[..header_len]).into_owned();
            let closing = state.block.as_ref().map(|block| {
                (
                    block.guard.clone(),
                    header == format!("%end {}", block.guard)
                        || header == format!("%error {}", block.guard),
                )
            });
            if let Some((_guard, is_close)) = closing {
                if is_close {
                    let block = state.block.take().expect("block exists");
                    if !block.ours {
                        return;
                    }
                    if header.starts_with("%error ") {
                        if let Some(request) = state.current.take() {
                            state.timer_gen += 1;
                            let message = if block.lines.is_empty() {
                                "tmux command failed".to_string()
                            } else {
                                block
                                    .lines
                                    .iter()
                                    .map(|line| String::from_utf8_lossy(line).into_owned())
                                    .collect::<Vec<_>>()
                                    .join("\n")
                            };
                            actions.push(Action::Reject(request.respond, message));
                        }
                        actions.push(Action::Pump);
                    } else if let Some(mut request) = state.current.take() {
                        request.results.push(block.lines);
                        if request.results.len() == request.commands.len() {
                            state.timer_gen += 1;
                            actions.push(Action::Complete {
                                respond: request.respond,
                                completed: request.completed,
                                results: request.results,
                            });
                            actions.push(Action::Pump);
                        } else {
                            state.current = Some(request);
                        }
                    }
                } else {
                    let block = state.block.as_mut().expect("block exists");
                    block.bytes += bytes.len();
                    if block.bytes > 32 * 1024 * 1024 {
                        actions.push(Action::Fail("tmux reply exceeded 32 MiB.".into()));
                    } else {
                        block.lines.push(bytes.to_vec());
                    }
                }
            } else if let Some((guard, ours)) = parse_begin(&header) {
                state.block = Some(Block {
                    guard,
                    ours,
                    lines: Vec::new(),
                    bytes: 0,
                });
            } else if let Some((pane, consumed)) = parse_output(&header) {
                actions.push(Action::Output(pane, tmux_bytes(&bytes[consumed..])));
            } else {
                actions.push(Action::Notify(header));
            }
        }
        for action in actions {
            match action {
                Action::Output(pane, data) => (self.output)(pane, data),
                Action::Notify(line) => (self.notify)(line),
                Action::Complete {
                    respond,
                    completed,
                    results,
                } => {
                    let outcome = if let Some(completed) = completed {
                        match completed(&results) {
                            Ok(()) => Ok(results),
                            Err(error) => Err(error),
                        }
                    } else {
                        Ok(results)
                    };
                    let _ = respond.send(outcome);
                }
                Action::Reject(respond, message) => {
                    let _ = respond.send(Err(message));
                }
                Action::Fail(message) => self.fail(message),
                Action::Pump => self.pump(),
            }
        }
    }

    pub fn stop(&self, message: Option<&str>) {
        let mut state = self.state.lock();
        if state.stopped {
            return;
        }
        state.stopped = true;
        state.timer_gen += 1;
        let error = message.unwrap_or("tmux detached").to_string();
        if let Some(request) = state.current.take() {
            let _ = request.respond.send(Err(error.clone()));
        }
        for request in state.queue.drain(..) {
            let _ = request.respond.send(Err(error.clone()));
        }
        state.block = None;
    }

    fn fail(&self, message: String) {
        if self.state.lock().stopped {
            return;
        }
        self.stop(Some(&message));
        (self.failure)(message);
    }
}

fn ready_err(message: &'static str) -> BoxFuture<'static, BatchResult> {
    Box::pin(async move { Err(message.to_string()) })
}

fn parse_begin(header: &str) -> Option<(String, bool)> {
    let rest = header.strip_prefix("%begin ")?;
    let parts: Vec<&str> = rest.split(' ').collect();
    if parts.len() != 3
        || parts
            .iter()
            .any(|part| part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    let sequence: u64 = parts[2].parse().ok()?;
    Some((rest.to_string(), sequence & 1 != 0))
}

fn pane_prefix(text: &str) -> Option<(String, usize)> {
    let rest = text.strip_prefix('%')?;
    let digits = rest.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits == 0 {
        return None;
    }
    Some((format!("%{}", &rest[..digits]), 1 + digits))
}

fn parse_output(header: &str) -> Option<(String, usize)> {
    if let Some(rest) = header.strip_prefix("%output ") {
        let (pane, length) = pane_prefix(rest)?;
        if rest.as_bytes().get(length) == Some(&b' ') {
            return Some((pane, "%output ".len() + length + 1));
        }
        return None;
    }
    let rest = header.strip_prefix("%extended-output ")?;
    let (pane, length) = pane_prefix(rest)?;
    if rest.as_bytes().get(length) != Some(&b' ') {
        return None;
    }
    let after = &rest[length + 1..];
    let colon = after.find(": ")?;
    Some((pane, "%extended-output ".len() + length + 1 + colon + 2))
}

/// Hex input prevents keys, quotes and newlines becoming tmux commands.
pub async fn send_tmux_bytes(client: &TmuxClient, pane: &str, bytes: &[u8]) -> Result<(), String> {
    if !is_pane_id(pane) {
        return Err("Invalid tmux pane".into());
    }
    for chunk in bytes.chunks(512) {
        let hex: Vec<String> = chunk.iter().map(|byte| format!("{byte:02x}")).collect();
        client
            .request(&format!("send-keys -H -t {pane} {}", hex.join(" ")))
            .await?;
    }
    Ok(())
}

fn is_pane_id(pane: &str) -> bool {
    pane.strip_prefix('%')
        .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
}

#[cfg(test)]
mod tests {
    use super::*;

    type Outputs = Arc<Mutex<Vec<(String, Vec<u8>)>>>;

    struct Fixture {
        client: TmuxClient,
        sent: Arc<Mutex<Vec<String>>>,
        outputs: Outputs,
        notifications: Arc<Mutex<Vec<String>>>,
    }

    fn fixture() -> Fixture {
        let sent = Arc::new(Mutex::new(Vec::new()));
        let outputs = Arc::new(Mutex::new(Vec::new()));
        let notifications = Arc::new(Mutex::new(Vec::new()));
        let failures = Arc::new(Mutex::new(Vec::new()));
        let sent_cb = sent.clone();
        let send: TmuxSend = Arc::new(move |line| {
            sent_cb.lock().push(line);
            Box::pin(async { Ok(()) })
        });
        let output_cb = outputs.clone();
        let output: TmuxOutput = Arc::new(move |pane, bytes| {
            output_cb.lock().push((pane, bytes));
        });
        let notify_cb = notifications.clone();
        let notify: TmuxNotify = Arc::new(move |line| notify_cb.lock().push(line));
        let failure_cb = failures.clone();
        let failure: TmuxFailure = Arc::new(move |message| failure_cb.lock().push(message));
        Fixture {
            client: TmuxClient::new(send, output, notify, failure),
            sent,
            outputs,
            notifications,
        }
    }

    fn lines(client: &TmuxClient, values: &[&str]) {
        for value in values {
            client.line(value.as_bytes());
        }
    }

    #[test]
    fn separates_startup_reply_notifications_and_commands() {
        let f = fixture();
        let reply = f.client.request("list-panes");
        lines(
            &f.client,
            &[
                "%begin 1 1 0",
                "%end 1 1 0",
                "%output %4 \\377\\033[H",
                "%window-add @2",
                "%begin 1 2 1",
                "%output %4 this is captured text",
                "%end 1 999 1",
                "%end 1 2 1",
            ],
        );
        let result = runtime().block_on(reply).unwrap();
        let text: Vec<String> = result
            .iter()
            .map(|line| String::from_utf8_lossy(line).into_owned())
            .collect();
        assert_eq!(
            text,
            vec!["%output %4 this is captured text", "%end 1 999 1"]
        );
        assert_eq!(
            f.outputs.lock().clone(),
            vec![("%4".to_string(), vec![255, 27, 91, 72])]
        );
        assert_eq!(f.notifications.lock().clone(), vec!["%window-add @2"]);
        f.client.stop(None);
    }

    #[test]
    fn completes_snapshot_batch_before_live_output_and_rejects_error_blocks() {
        let f = fixture();
        let order = Arc::new(Mutex::new(Vec::<&'static str>::new()));
        let order_cb = order.clone();
        let output_order = order.clone();
        let outputs = f.outputs.clone();
        let _ = outputs;
        let completed: TmuxCompleted = Arc::new(move |_| {
            order_cb.lock().push("completed");
            Ok(())
        });
        let capture = f.client.batch(
            vec!["capture-pane".into(), "display-message".into()],
            Some(completed),
        );
        let next = f.client.request("list-windows");
        assert_eq!(f.sent.lock().len(), 1);
        lines(
            &f.client,
            &[
                "%begin 1 1 1",
                "screen",
                "%end 1 1 1",
                "%begin 1 2 1",
                "modes",
                "%end 1 2 1",
                "%output %0 live",
            ],
        );
        let groups = runtime().block_on(capture).unwrap();
        let groups: Vec<Vec<String>> = groups
            .into_iter()
            .map(|group| {
                group
                    .into_iter()
                    .map(|line| String::from_utf8_lossy(&line).into_owned())
                    .collect()
            })
            .collect();
        assert_eq!(
            groups,
            vec![vec!["screen".to_string()], vec!["modes".to_string()]]
        );
        assert_eq!(f.sent.lock().last().unwrap(), "list-windows\n");
        lines(&f.client, &["%begin 1 3 1", "%error 1 3 1"]);
        let error = runtime().block_on(next).unwrap_err();
        assert_eq!(error, "tmux command failed");
        let _ = output_order;
        f.client.stop(None);
    }

    #[test]
    fn stop_rejects_pending_and_queued_requests() {
        let f = fixture();
        let one = f.client.request("list-panes");
        let two = f.client.request("send-keys");
        f.client.stop(None);
        assert_eq!(runtime().block_on(one).unwrap_err(), "tmux detached");
        assert_eq!(runtime().block_on(two).unwrap_err(), "tmux detached");
    }

    #[test]
    fn sends_literal_hex_bytes_and_validates_pane_ids() {
        let holder: Arc<Mutex<Option<TmuxClient>>> = Arc::new(Mutex::new(None));
        let sent = Arc::new(Mutex::new(Vec::new()));
        let sent_cb = sent.clone();
        let holder_cb = holder.clone();
        let send: TmuxSend = Arc::new(move |line| {
            sent_cb.lock().push(line.clone());
            if line.starts_with("send-keys")
                && let Some(client) = holder_cb.lock().clone()
            {
                client.line(b"%begin 1 1 1");
                client.line(b"%end 1 1 1");
            }
            Box::pin(async { Ok(()) })
        });
        let client = TmuxClient::new(
            send,
            Arc::new(|_, _| {}),
            Arc::new(|_| {}),
            Arc::new(|_| {}),
        );
        *holder.lock() = Some(client.clone());
        runtime()
            .block_on(send_tmux_bytes(
                &client,
                "%3",
                "你\n'; kill-server\r".as_bytes(),
            ))
            .unwrap();
        assert_eq!(
            sent.lock()[0],
            "send-keys -H -t %3 e4 bd a0 0a 27 3b 20 6b 69 6c 6c 2d 73 65 72 76 65 72 0d\n"
        );
        let error = runtime()
            .block_on(send_tmux_bytes(&client, "%3;kill-server", b"x"))
            .unwrap_err();
        assert_eq!(error, "Invalid tmux pane");
        client.stop(None);
    }
}
