use std::path::{Path, PathBuf};

use base64::{engine::general_purpose::STANDARD as B64, Engine as _};

use crate::commands::{
    read_app_data, zmodem_create_file, zmodem_file_info, zmodem_finish_file, zmodem_read_chunk,
    zmodem_write_chunk,
};
use crate::fs_local;
use crate::model::{
    split_command_line, AppData, AuthKind, CommandScope, FileEntry, LineEnding, RecordingFormat,
    SavedCommand, SessionGroup, SessionKind, SessionProfile, Theme, APP_DATA_APP,
    APP_DATA_EXTENSION, APP_DATA_FORMAT,
};
use crate::session::{join_remote, sort_entries, TransferProgress};
use crate::ssh_config::{self, SshConfigEntry};
use crate::store::{
    is_data_file_path, portable_data_dir_in, save_startup_theme_at, save_window_geometry_at,
    startup_theme_at, startup_window_at, Store, WindowGeometry,
};

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("edgeterm-test-{tag}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

/// A progress channel for tests that only care about the result.
fn silent_progress() -> tauri::ipc::Channel<TransferProgress> {
    tauri::ipc::Channel::new(|_| Ok(()))
}

#[test]
fn dropping_a_folder_on_the_filer_merges_it_into_the_shown_directory() {
    let dir = temp_dir("copy-into");
    let source = dir.join("project");
    std::fs::create_dir_all(source.join("src")).unwrap();
    std::fs::write(source.join("README.md"), b"hello").unwrap();
    std::fs::write(source.join("src/main.rs"), vec![7; 40]).unwrap();
    let destination = dir.join("shown");
    // An existing folder of the same name is merged into, and a file already
    // there is replaced — the rules a download into a local folder follows.
    std::fs::create_dir_all(destination.join("project")).unwrap();
    std::fs::write(destination.join("project/keep.txt"), b"kept").unwrap();
    std::fs::write(destination.join("project/README.md"), b"stale").unwrap();

    let summary = fs_local::copy_into(
        source.to_str().unwrap(),
        destination.to_str().unwrap(),
        &silent_progress(),
    )
    .unwrap();

    assert_eq!(summary.files, 2);
    assert_eq!(summary.skipped, 0);
    let copied = destination.join("project");
    assert_eq!(std::fs::read(copied.join("README.md")).unwrap(), b"hello");
    assert_eq!(
        std::fs::read(copied.join("src/main.rs")).unwrap(),
        vec![7; 40]
    );
    assert_eq!(std::fs::read(copied.join("keep.txt")).unwrap(), b"kept");

    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn dropping_an_item_on_the_folder_it_lives_in_leaves_it_alone() {
    let dir = temp_dir("copy-self");
    let file = dir.join("notes.txt");
    std::fs::write(&file, b"original").unwrap();

    // Copying a path onto itself would truncate it, so it is skipped instead.
    let summary = fs_local::copy_into(
        file.to_str().unwrap(),
        dir.to_str().unwrap(),
        &silent_progress(),
    )
    .unwrap();
    assert_eq!((summary.files, summary.skipped), (0, 1));
    assert_eq!(std::fs::read(&file).unwrap(), b"original");

    let folder = dir.join("tree");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("inner.txt"), b"inner").unwrap();
    let summary = fs_local::copy_into(
        folder.to_str().unwrap(),
        dir.to_str().unwrap(),
        &silent_progress(),
    )
    .unwrap();
    assert_eq!((summary.files, summary.skipped), (0, 1));
    assert_eq!(std::fs::read(folder.join("inner.txt")).unwrap(), b"inner");

    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_copy_refuses_a_destination_inside_its_own_source() {
    let dir = temp_dir("copy-loop");
    let source = dir.join("outer");
    std::fs::create_dir_all(source.join("inner")).unwrap();

    assert!(fs_local::copy_into(
        source.to_str().unwrap(),
        source.join("inner").to_str().unwrap(),
        &silent_progress(),
    )
    .is_err());

    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(unix)]
#[test]
fn a_copy_follows_file_links_skips_directory_links_and_never_writes_through_one() {
    let dir = temp_dir("copy-links");
    let source = dir.join("tree");
    std::fs::create_dir_all(source.join("real")).unwrap();
    std::fs::write(source.join("real/data.bin"), vec![1; 10]).unwrap();
    std::os::unix::fs::symlink(source.join("real/data.bin"), source.join("alias.bin")).unwrap();
    std::os::unix::fs::symlink(&source, source.join("loop")).unwrap();
    std::os::unix::fs::symlink(source.join("missing"), source.join("dangling")).unwrap();
    let destination = dir.join("shown");
    std::fs::create_dir_all(&destination).unwrap();

    let summary = fs_local::copy_into(
        source.to_str().unwrap(),
        destination.to_str().unwrap(),
        &silent_progress(),
    )
    .unwrap();

    assert_eq!((summary.files, summary.skipped), (2, 0));
    let copied = destination.join("tree");
    assert!(copied.join("alias.bin").is_file());
    assert!(copied.join("real/data.bin").is_file());
    assert!(!copied.join("loop").exists());
    assert!(!copied.join("dangling").exists());

    // A link already sitting where a file would land must not be written
    // through: the write would land wherever it points.
    let outside = dir.join("outside.txt");
    std::fs::write(&outside, b"untouched").unwrap();
    let planted = dir.join("planted");
    std::fs::create_dir_all(&planted).unwrap();
    std::os::unix::fs::symlink(&outside, planted.join("notes.txt")).unwrap();
    std::fs::write(dir.join("notes.txt"), b"new").unwrap();
    assert!(fs_local::copy_into(
        dir.join("notes.txt").to_str().unwrap(),
        planted.to_str().unwrap(),
        &silent_progress(),
    )
    .is_err());
    assert_eq!(std::fs::read(&outside).unwrap(), b"untouched");

    std::fs::remove_dir_all(&dir).unwrap();
}

pub(crate) fn profile(kind: SessionKind) -> SessionProfile {
    SessionProfile {
        id: String::new(),
        name: "test".into(),
        kind,
        color: None,
        group_id: None,
        encoding: None,
        locale: None,
        backspace: None,
        record: false,
        record_dir: None,
        record_format: None,
        shell: None,
        cwd: None,
        host: None,
        port: None,
        username: None,
        auth: None,
        password: None,
        private_key_path: None,
        passphrase: None,
        jump_profile_id: None,
        port_name: None,
        baud_rate: None,
        data_bits: None,
        stop_bits: None,
        parity: None,
        flow_control: None,
    }
}

fn group(name: &str, kind: SessionKind, parent_id: Option<&str>) -> SessionGroup {
    SessionGroup {
        id: String::new(),
        name: name.into(),
        kind,
        parent_id: parent_id.map(str::to_string),
    }
}

fn entry(name: &str, is_dir: bool) -> FileEntry {
    FileEntry {
        name: name.to_string(),
        path: format!("/{name}"),
        is_dir,
        is_symlink: false,
        size: 0,
        modified: None,
        permissions: None,
        owner: None,
        group: None,
    }
}

#[test]
fn join_remote_builds_absolute_paths() {
    assert_eq!(
        join_remote("/home/lijian", "notes.txt"),
        "/home/lijian/notes.txt"
    );
    // A trailing slash must not produce a doubled separator.
    assert_eq!(
        join_remote("/home/lijian/", "notes.txt"),
        "/home/lijian/notes.txt"
    );
    assert_eq!(join_remote("/", "etc"), "/etc");
    assert_eq!(join_remote("", "etc"), "/etc");
    // An already-absolute name wins over the base.
    assert_eq!(join_remote("/home", "/var/log"), "/var/log");
}

#[test]
fn sort_entries_puts_directories_first_then_folds_case() {
    let mut entries = vec![
        entry("zebra.txt", false),
        entry("Apple", true),
        entry("beta.txt", false),
        entry("charlie", true),
    ];
    sort_entries(&mut entries);

    let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, vec!["Apple", "charlie", "beta.txt", "zebra.txt"]);
}

#[test]
fn profile_renders_its_address_per_protocol() {
    let mut ssh = profile(SessionKind::Ssh);
    ssh.host = Some("serverx".into());
    ssh.port = Some(9090);
    assert_eq!(ssh.protocol(), "ssh");
    assert_eq!(ssh.address(), "serverx:9090");

    // Port defaults to 22 when unset.
    ssh.port = None;
    assert_eq!(ssh.address(), "serverx:22");

    let mut ftp = profile(SessionKind::Ftp);
    ftp.host = Some("files.example.com".into());
    assert_eq!(ftp.protocol(), "ftp");
    assert_eq!(ftp.address(), "files.example.com:21");
    ftp.port = Some(2121);
    assert_eq!(ftp.address(), "files.example.com:2121");

    let mut sftp = profile(SessionKind::Sftp);
    sftp.host = Some("files.example.com".into());
    assert_eq!(sftp.protocol(), "sftp");
    // SFTP rides SSH, so it defaults to the SSH port.
    assert_eq!(sftp.address(), "files.example.com:22");
    sftp.port = Some(2222);
    assert_eq!(sftp.address(), "files.example.com:2222");

    let mut serial = profile(SessionKind::Serial);
    serial.port_name = Some("/dev/tty.usbserial".into());
    serial.baud_rate = Some(921_600);
    assert_eq!(serial.protocol(), "serial");
    assert_eq!(serial.address(), "/dev/tty.usbserial@921600");

    let mut local = profile(SessionKind::Local);
    local.shell = Some("/bin/zsh".into());
    assert_eq!(local.protocol(), "shell");
    assert_eq!(local.address(), "/bin/zsh");
}

#[test]
fn blank_shell_field_means_the_default_shell() {
    let default = crate::model::default_shell();
    let mut local = profile(SessionKind::Local);
    assert_eq!(local.shell_command_line(), default);
    local.shell = Some("   ".into());
    assert_eq!(local.shell_command_line(), default);
    assert_eq!(local.address(), default);
    local.shell = Some("  wsl.exe -d Ubuntu ".into());
    assert_eq!(local.shell_command_line(), "wsl.exe -d Ubuntu");
}

#[test]
fn shell_command_line_splits_into_program_and_arguments() {
    let words = |s: &str| split_command_line(s, false).unwrap();
    assert_eq!(words("/bin/zsh"), ["/bin/zsh"]);
    assert_eq!(words("/bin/zsh -l"), ["/bin/zsh", "-l"]);
    assert_eq!(
        words("  pwsh   -NoLogo\t-NoProfile "),
        ["pwsh", "-NoLogo", "-NoProfile"]
    );
    // Quotes group words with spaces and are removed; `""` is an empty argument.
    assert_eq!(
        words(r#""/Applications/My Shell/sh" 'a b' c"#),
        ["/Applications/My Shell/sh", "a b", "c"]
    );
    assert_eq!(words("sh -c \"\""), ["sh", "-c", ""]);
    assert_eq!(words(r#"pre"fix ed"post"#), ["prefix edpost"]);
    // POSIX escapes: a backslash outside quotes, the shell-escapable set
    // inside double quotes, nothing inside single quotes.
    assert_eq!(words(r"a\ b"), ["a b"]);
    assert_eq!(words(r#""say \"hi\" \$x \n""#), [r#"say "hi" $x \n"#]);
    assert_eq!(words(r"'no \escape'"), [r"no \escape"]);

    assert!(split_command_line("", false).is_err());
    assert!(split_command_line("   ", false).is_err());
    assert!(split_command_line(r#"sh "unterminated"#, false).is_err());
    assert!(split_command_line("sh 'unterminated", false).is_err());
    assert!(split_command_line(r"sh \", false).is_err());
}

#[test]
fn windows_shell_command_line_keeps_backslashes_and_single_quotes() {
    let words = |s: &str| split_command_line(s, true).unwrap();
    assert_eq!(words("wsl.exe -d Ubuntu"), ["wsl.exe", "-d", "Ubuntu"]);
    assert_eq!(
        words(r#""C:\Program Files\PowerShell\7\pwsh.exe" -NoLogo"#),
        [r"C:\Program Files\PowerShell\7\pwsh.exe", "-NoLogo"]
    );
    assert_eq!(
        words(r"C:\Windows\System32\cmd.exe /k"),
        [r"C:\Windows\System32\cmd.exe", "/k"]
    );
    // `'` is not a quote in cmd and a trailing backslash is a path character.
    assert_eq!(words("pwsh -c 'Get-Date'"), ["pwsh", "-c", "'Get-Date'"]);
    assert_eq!(words(r"cmd /k cd C:\"), ["cmd", "/k", "cd", r"C:\"]);
    assert!(split_command_line(r#"pwsh "unterminated"#, true).is_err());
}

#[test]
fn store_duplicates_profiles_with_their_credentials() {
    let dir = temp_dir("store-duplicate");
    let store = Store::load_from(dir.join("sessions.json"));

    let mut web = profile(SessionKind::Ssh);
    web.name = "web".into();
    web.host = Some("10.0.0.1".into());
    web.password = Some("hunter2".into());
    let web = store.save(web).expect("save");
    let mut db = profile(SessionKind::Ssh);
    db.name = "db".into();
    let db = store.save(db).expect("save");

    let copy = store.duplicate(&web.id).expect("duplicate");
    assert_ne!(copy.id, web.id);
    assert_eq!(copy.name, "web (copy)");
    assert_eq!(copy.host.as_deref(), Some("10.0.0.1"));
    assert_eq!(copy.password, None, "the returned copy carries no secret");
    let ids: Vec<_> = store.list().into_iter().map(|p| p.id).collect();
    assert_eq!(ids, [web.id.clone(), copy.id.clone(), db.id.clone()]);
    assert_eq!(
        store.get(&copy.id).expect("get").and_then(|p| p.password),
        Some("hunter2".into())
    );

    // Copies count on from the original's name, and the copies' secrets are
    // their own: deleting one leaves the others intact.
    let again = store.duplicate(&web.id).expect("duplicate");
    assert_eq!(again.name, "web (copy 2)");
    let of_copy = store.duplicate(&copy.id).expect("duplicate");
    assert_eq!(of_copy.name, "web (copy 3)");
    store.delete(&copy.id).expect("delete");
    assert_eq!(
        store.get(&again.id).expect("get").and_then(|p| p.password),
        Some("hunter2".into())
    );

    assert!(store.duplicate("missing").is_err());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn store_assigns_ids_and_round_trips_profiles() {
    let dir = temp_dir("store");
    let path = dir.join("sessions.json");
    let store = Store::load_from(path.clone());

    let mut p = profile(SessionKind::Ssh);
    p.name = "serverx".into();
    p.host = Some("10.0.0.1".into());
    let saved = store.save(p).expect("save");

    assert!(!saved.id.is_empty(), "an id should be minted on first save");
    assert_eq!(store.list().len(), 1);
    assert_eq!(
        store.get(&saved.id).expect("get").map(|p| p.name),
        Some("serverx".into())
    );

    // Saving the same id updates in place rather than appending.
    let mut updated = saved.clone();
    updated.name = "serverx-prod".into();
    store.save(updated).expect("update");
    assert_eq!(store.list().len(), 1);
    assert_eq!(
        store.get(&saved.id).expect("get").map(|p| p.name),
        Some("serverx-prod".into())
    );

    // A fresh store reads back what was persisted.
    let reloaded = Store::load_from(path);
    assert_eq!(reloaded.list().len(), 1);

    store.delete(&saved.id).expect("delete");
    assert!(store.list().is_empty());

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn store_resolves_jump_host_chains_and_refuses_loops() {
    let dir = temp_dir("jump");
    let store = Store::load_from(dir.join("sessions.json"));

    let mut bastion = profile(SessionKind::Ssh);
    bastion.name = "bastion".into();
    bastion.host = Some("bastion.example".into());
    bastion.password = Some("pw-bastion".into());
    let bastion = store.save(bastion).expect("save bastion");

    let mut master = profile(SessionKind::Ssh);
    master.name = "master".into();
    master.host = Some("10.0.0.1".into());
    master.jump_profile_id = Some(bastion.id.clone());
    let master = store.save(master).expect("save master");

    let mut node = profile(SessionKind::Sftp);
    node.name = "node".into();
    node.host = Some("10.0.0.7".into());
    node.jump_profile_id = Some(master.id.clone());
    let node = store.save(node).expect("save node");

    // First hop first, and each hop carries its stored credentials so the
    // connection code can authenticate on it.
    let chain = store.jump_chain(&node).expect("chain");
    let names: Vec<&str> = chain.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["bastion", "master"]);
    assert_eq!(chain[0].password.as_deref(), Some("pw-bastion"));
    assert!(store.jump_chain(&bastion).expect("direct").is_empty());

    // bastion → node → master → bastion would loop: refused, not saved.
    let mut looped = store.get(&bastion.id).expect("get").expect("bastion");
    looped.jump_profile_id = Some(node.id.clone());
    assert!(store.save(looped).is_err());
    assert!(store
        .get(&bastion.id)
        .expect("get")
        .expect("bastion")
        .jump_profile_id
        .is_none());

    // A jump host must be an existing SSH transport, and only an SSH
    // transport can have one: anything else falls back to a direct
    // connection, like a stale group id.
    let mut stale = profile(SessionKind::Ssh);
    stale.jump_profile_id = Some("no-such-profile".into());
    assert!(store.save(stale).expect("save").jump_profile_id.is_none());
    let mut plain_ftp = profile(SessionKind::Ftp);
    plain_ftp.name = "ftp".into();
    let plain_ftp = store.save(plain_ftp).expect("save ftp");
    let mut via_ftp = profile(SessionKind::Ssh);
    via_ftp.jump_profile_id = Some(plain_ftp.id.clone());
    assert!(store.save(via_ftp).expect("save").jump_profile_id.is_none());
    let mut local = profile(SessionKind::Local);
    local.jump_profile_id = Some(bastion.id.clone());
    assert!(store.save(local).expect("save").jump_profile_id.is_none());

    // The reference survives a restart, and a deleted jump host is reported
    // when the dependent session is opened rather than silently bypassed.
    let reloaded = Store::load_from(dir.join("sessions.json"));
    let node = reloaded.get(&node.id).expect("get").expect("node");
    assert_eq!(node.jump_profile_id.as_deref(), Some(master.id.as_str()));
    reloaded.delete(&master.id).expect("delete master");
    let error = reloaded.jump_chain(&node).expect_err("missing jump host");
    assert!(error.to_string().contains("no longer exists"), "{error}");

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn store_persists_sender_commands_across_restarts() {
    let dir = temp_dir("sender-commands");
    let path = dir.join("sessions.json");
    let store = Store::load_from(path.clone());

    let saved = store
        .save_sender_command(SavedCommand {
            id: String::new(),
            name: "List files".into(),
            text: "ls -la".into(),
            ending: LineEnding::Lf,
            scope: CommandScope::Global,
            color: None,
        })
        .expect("save sender command");
    assert!(!saved.id.is_empty());

    let mut updated = saved.clone();
    updated.ending = LineEnding::Crlf;
    store
        .save_sender_command(updated.clone())
        .expect("update sender command");
    assert_eq!(store.list_sender_commands(), vec![updated.clone()]);

    let reloaded = Store::load_from(path);
    assert_eq!(reloaded.list_sender_commands(), vec![updated]);
    reloaded
        .delete_sender_command(&saved.id)
        .expect("delete sender command");
    assert!(Store::load_from(dir.join("sessions.json"))
        .list_sender_commands()
        .is_empty());

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn sender_commands_saved_with_a_format_still_load() {
    // Files written before hex sending was removed carry a `format` per
    // command; it is ignored and the command is sent as text. A parse
    // failure here would silently empty the library (`read_json` falls back
    // to nothing), so this is the compatibility check that matters.
    let dir = temp_dir("sender-format");
    std::fs::write(
        dir.join("sender_commands.json"),
        r#"[{"id":"a","name":"frame","text":"DE AD","format":"hex","ending":"crlf","scope":{"type":"global"}},
            {"id":"b","name":"ls","text":"ls","format":"text","ending":"lf","scope":{"type":"kind","kind":"ssh"}}]"#,
    )
    .expect("write legacy file");
    let commands = Store::load_from(dir.join("sessions.json")).list_sender_commands();
    assert_eq!(commands.len(), 2);
    assert_eq!(commands[0].text, "DE AD");
    assert_eq!(commands[0].ending, LineEnding::Crlf);
    assert_eq!(
        commands[1].scope,
        CommandScope::Kind {
            kind: SessionKind::Ssh
        }
    );

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn sender_command_colors_round_trip_and_default_to_none() {
    let dir = temp_dir("sender-color");
    let path = dir.join("sessions.json");
    let store = Store::load_from(path.clone());

    let tinted = store
        .save_sender_command(SavedCommand {
            color: Some("teal".into()),
            ..command("deploy", "make deploy")
        })
        .expect("save tinted");
    let plain = store
        .save_sender_command(command("ls", "ls"))
        .expect("save plain");

    // An untinted tag writes no `color`, so an older build reads back
    // exactly what it wrote.
    let json = std::fs::read_to_string(dir.join("sender_commands.json")).expect("read file");
    assert_eq!(json.matches("\"color\"").count(), 1, "{json}");

    let reloaded = Store::load_from(path).list_sender_commands();
    assert_eq!(reloaded, vec![tinted, plain]);

    // A palette name from a newer build is kept as text rather than failing
    // the whole file (`read_json` would then empty the library).
    let future: SavedCommand = serde_json::from_str(
        r#"{"id":"f","name":"x","text":"x","ending":"lf","color":"chartreuse"}"#,
    )
    .expect("unknown color still parses");
    assert_eq!(future.color.as_deref(), Some("chartreuse"));

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn recording_settings_round_trip_and_default_to_off() {
    let dir = temp_dir("recording");
    let path = dir.join("sessions.json");
    let store = Store::load_from(path.clone());

    let mut recorded = profile(SessionKind::Ssh);
    recorded.record = true;
    recorded.record_dir = Some("/tmp/rec".into());
    recorded.record_format = Some(RecordingFormat::Raw);
    let recorded = store.save(recorded).expect("save");
    let back = Store::load_from(path.clone())
        .get(&recorded.id)
        .expect("get")
        .expect("saved profile");
    assert!(back.record);
    assert_eq!(back.record_dir.as_deref(), Some("/tmp/rec"));
    assert_eq!(back.record_format, Some(RecordingFormat::Raw));

    // An untouched profile writes none of the recording fields, so a file an
    // older build reads back is exactly what it wrote; missing fields mean
    // "off" and plain-text format.
    let mut plain = profile(SessionKind::Local);
    plain.name = "plain".into();
    let plain = store.save(plain).expect("save plain");
    let json = std::fs::read_to_string(&path).expect("read sessions.json");
    assert_eq!(json.matches("\"record\"").count(), 1, "{json}");
    assert_eq!(json.matches("\"recordDir\"").count(), 1, "{json}");
    assert_eq!(json.matches("\"recordFormat\"").count(), 1, "{json}");
    let plain = Store::load_from(path)
        .get(&plain.id)
        .expect("get")
        .expect("plain profile");
    assert!(!plain.record);
    assert!(plain.record_dir.is_none());
    assert!(plain.record_format.is_none());

    std::fs::remove_dir_all(&dir).ok();
}

fn command(name: &str, text: &str) -> SavedCommand {
    SavedCommand {
        id: String::new(),
        name: name.into(),
        text: text.into(),
        ending: LineEnding::Lf,
        scope: CommandScope::Global,
        color: None,
    }
}

fn scoped(name: &str, scope: CommandScope) -> SavedCommand {
    SavedCommand {
        scope,
        ..command(name, "ls")
    }
}

#[test]
fn sender_command_scopes_fall_back_and_follow_their_targets() {
    let dir = temp_dir("scopes");
    let path = dir.join("sessions.json");
    let store = Store::load_from(path.clone());

    // Files written before scopes existed load as global.
    let legacy: SavedCommand =
        serde_json::from_str(r#"{"id":"l","name":"x","text":"x","format":"text","ending":"lf"}"#)
            .expect("legacy command");
    assert_eq!(legacy.scope, CommandScope::Global);

    let parent = store
        .save_group(group("Prod", SessionKind::Ssh, None))
        .expect("parent");
    let child = store
        .save_group(group("EU", SessionKind::Ssh, Some(&parent.id)))
        .expect("child");
    let mut ssh = profile(SessionKind::Ssh);
    ssh.group_id = Some(child.id.clone());
    let ssh = store.save(ssh).expect("ssh");
    let serial = store.save(profile(SessionKind::Serial)).expect("serial");

    // Dangling references fall back to global at save time.
    let dangling = store
        .save_sender_command(scoped(
            "dangling",
            CommandScope::Profile { id: "nope".into() },
        ))
        .expect("save dangling");
    assert_eq!(dangling.scope, CommandScope::Global);

    let on_ssh = store
        .save_sender_command(scoped("ssh", CommandScope::Profile { id: ssh.id.clone() }))
        .expect("save ssh");
    let on_serial = store
        .save_sender_command(scoped(
            "serial",
            CommandScope::Profile {
                id: serial.id.clone(),
            },
        ))
        .expect("save serial");
    let on_child = store
        .save_sender_command(scoped(
            "child",
            CommandScope::Group {
                id: child.id.clone(),
            },
        ))
        .expect("save child");
    let on_parent = store
        .save_sender_command(scoped(
            "parent",
            CommandScope::Group {
                id: parent.id.clone(),
            },
        ))
        .expect("save parent");
    let scope_of = |store: &Store, id: &str| {
        store
            .list_sender_commands()
            .into_iter()
            .find(|c| c.id == id)
            .expect("command")
            .scope
    };

    // A deleted profile takes its own commands with it; the rest stay put.
    let count_before = store.list_sender_commands().len();
    store.delete(&ssh.id).expect("delete ssh");
    store.delete(&serial.id).expect("delete serial");
    let commands = store.list_sender_commands();
    assert_eq!(commands.len(), count_before - 2);
    assert!(commands
        .iter()
        .all(|c| c.id != on_ssh.id && c.id != on_serial.id));
    assert_eq!(
        scope_of(&store, &on_child.id),
        CommandScope::Group {
            id: child.id.clone()
        }
    );

    // A deleted group takes its subtree along: nested groups, their sessions
    // and the commands scoped to any of them. Global commands stay.
    let ids = |store: &Store| -> Vec<String> {
        store
            .list_sender_commands()
            .into_iter()
            .map(|c| c.id)
            .collect()
    };
    store.delete_group(&child.id).expect("delete child");
    assert!(!ids(&store).contains(&on_child.id));
    assert!(ids(&store).contains(&on_parent.id));
    store.delete_group(&parent.id).expect("delete parent");
    assert!(!ids(&store).contains(&on_parent.id));
    assert!(ids(&store).contains(&dangling.id));

    // The removals were persisted.
    let reloaded = Store::load_from(path);
    let remaining = ids(&reloaded);
    assert!(!remaining.contains(&on_ssh.id));
    assert!(!remaining.contains(&on_parent.id));
    assert!(remaining.contains(&dangling.id));

    // An import resolves scopes against the merged lists: a profile that
    // arrives in the same file is a valid target, an unknown one is not.
    let mut imported = profile(SessionKind::Local);
    imported.id = "imported-profile".into();
    let summary = reloaded
        .import_data(AppData {
            app: APP_DATA_APP.into(),
            format: APP_DATA_FORMAT,
            exported_at: None,
            settings: None,
            profiles: vec![imported],
            groups: vec![],
            sender_commands: vec![
                scoped(
                    "known",
                    CommandScope::Profile {
                        id: "imported-profile".into(),
                    },
                ),
                scoped("unknown", CommandScope::Group { id: "gone".into() }),
            ],
        })
        .expect("import");
    assert_eq!(summary.sender_commands, 2);
    let commands = reloaded.list_sender_commands();
    let find = |name: &str| commands.iter().find(|c| c.name == name).expect(name);
    assert_eq!(
        find("known").scope,
        CommandScope::Profile {
            id: "imported-profile".into()
        }
    );
    assert_eq!(find("unknown").scope, CommandScope::Global);

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn store_snapshot_never_carries_credentials() {
    let dir = temp_dir("export");
    let store = Store::load_from(dir.join("sessions.json"));

    let mut ssh = profile(SessionKind::Ssh);
    ssh.auth = Some(AuthKind::Password);
    ssh.password = Some("hunter2".into());
    let ssh = store.save(ssh).expect("save ssh");
    let mut key = profile(SessionKind::Ssh);
    key.auth = Some(AuthKind::PublicKey);
    key.private_key_path = Some("/home/me/.ssh/id_ed25519".into());
    key.passphrase = Some("secret".into());
    store.save(key).expect("save key");
    let group = store
        .save_group(group("Prod", SessionKind::Ssh, None))
        .expect("save group");
    store
        .save_sender_command(command("List", "ls"))
        .expect("save command");

    let data = store.snapshot();
    assert_eq!(data.app, APP_DATA_APP);
    assert_eq!(data.format, APP_DATA_FORMAT);
    assert_eq!(data.profiles.len(), 2);
    assert!(data
        .profiles
        .iter()
        .all(|p| p.password.is_none() && p.passphrase.is_none()));
    assert_eq!(data.profiles[0].id, ssh.id);
    assert_eq!(
        data.profiles[1].private_key_path.as_deref(),
        Some("/home/me/.ssh/id_ed25519")
    );
    assert_eq!(data.groups, vec![group]);
    assert_eq!(data.sender_commands.len(), 1);

    let json = serde_json::to_string(&data).expect("serialize");
    assert!(!json.contains("hunter2"));
    assert!(!json.contains("secret"));
    // The local secrets stay usable for reconnects.
    assert_eq!(
        store.get(&ssh.id).expect("get").and_then(|p| p.password),
        Some("hunter2".into())
    );

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn store_import_merges_by_id_and_drops_secrets_and_bad_links() {
    let dir = temp_dir("import");
    let path = dir.join("sessions.json");
    let store = Store::load_from(path.clone());

    let mut local = profile(SessionKind::Ssh);
    local.name = "before".into();
    local.auth = Some(AuthKind::Password);
    local.password = Some("keep-me".into());
    let local = store.save(local).expect("save local");
    let existing_group = store
        .save_group(group("Existing", SessionKind::Ssh, None))
        .expect("save group");
    let existing_command = store
        .save_sender_command(command("Old", "ls"))
        .expect("save command");

    let mut replaced = local.clone();
    replaced.name = "after".into();
    replaced.password = Some("from-file".into());
    replaced.group_id = Some(existing_group.id.clone());
    let mut orphan = profile(SessionKind::Serial);
    orphan.id = "serial-1".into();
    // A serial profile cannot live in an SSH group.
    orphan.group_id = Some(existing_group.id.clone());
    let mut stray = profile(SessionKind::Ssh);
    stray.id = "ssh-2".into();
    stray.group_id = Some("no-such-group".into());
    let mut fresh = profile(SessionKind::Local);
    fresh.passphrase = Some("x".into());

    let mut renamed_command = existing_command.clone();
    renamed_command.name = "Renamed".into();

    let data = AppData {
        app: APP_DATA_APP.into(),
        format: APP_DATA_FORMAT,
        exported_at: None,
        settings: None,
        profiles: vec![replaced, orphan, stray, fresh],
        groups: vec![
            SessionGroup {
                id: "a".into(),
                name: "  A  ".into(),
                kind: SessionKind::Ssh,
                parent_id: Some("b".into()),
            },
            SessionGroup {
                id: "b".into(),
                name: "B".into(),
                kind: SessionKind::Ssh,
                parent_id: Some("a".into()),
            },
            SessionGroup {
                id: "c".into(),
                name: "C".into(),
                kind: SessionKind::Serial,
                parent_id: Some("a".into()),
            },
            SessionGroup {
                id: "d".into(),
                name: "D".into(),
                kind: SessionKind::Ssh,
                parent_id: Some("missing".into()),
            },
            group("   ", SessionKind::Ssh, None),
            // Same id as an existing group of another kind: refused.
            SessionGroup {
                id: existing_group.id.clone(),
                name: "Existing".into(),
                kind: SessionKind::Ftp,
                parent_id: None,
            },
        ],
        sender_commands: vec![renamed_command.clone(), command("New", "pwd")],
    };

    let summary = store.import_data(data).expect("import");
    assert_eq!(summary.profiles, 4);
    assert_eq!(summary.groups, 4);
    assert_eq!(summary.sender_commands, 2);
    assert_eq!(summary.skipped_sender_commands, 0);

    let profiles = store.list();
    assert_eq!(profiles.len(), 4);
    assert!(profiles
        .iter()
        .all(|p| p.password.is_none() && p.passphrase.is_none()));
    let after = profiles
        .iter()
        .find(|p| p.id == local.id)
        .expect("replaced");
    assert_eq!(after.name, "after");
    assert_eq!(after.group_id.as_deref(), Some(existing_group.id.as_str()));
    // Local credentials survive a same-id import; the file's password is ignored.
    assert_eq!(
        store.get(&local.id).expect("get").and_then(|p| p.password),
        Some("keep-me".into())
    );
    assert_eq!(
        profiles
            .iter()
            .find(|p| p.id == "serial-1")
            .unwrap()
            .group_id,
        None
    );
    assert_eq!(
        profiles.iter().find(|p| p.id == "ssh-2").unwrap().group_id,
        None
    );
    assert!(profiles.iter().all(|p| !p.id.is_empty()));

    let groups = store.list_groups();
    // The blank-named group and the kind-changing one were refused.
    assert_eq!(groups.len(), 5);
    let find = |id: &str| groups.iter().find(|g| g.id == id).expect(id);
    assert_eq!(find(&existing_group.id).kind, SessionKind::Ssh);
    assert_eq!(find("a").name, "A");
    // The a ↔ b cycle is broken at one end, "c" cannot hang under another
    // kind, and "d" pointed nowhere.
    let linked: Vec<_> = ["a", "b"]
        .iter()
        .filter(|id| find(id).parent_id.is_some())
        .collect();
    assert_eq!(linked.len(), 1);
    assert_eq!(find("c").parent_id, None);
    assert_eq!(find("d").parent_id, None);

    let commands = store.list_sender_commands();
    assert_eq!(commands.len(), 2);
    assert_eq!(commands[0], renamed_command);
    assert_eq!(commands[1].name, "New");

    // Everything was persisted, and reopening is safe.
    let reloaded = Store::load_from(path);
    assert_eq!(reloaded.list().len(), 4);
    assert_eq!(reloaded.list_groups().len(), 5);
    assert_eq!(reloaded.list_sender_commands().len(), 2);

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn store_import_refuses_foreign_or_newer_files() {
    let dir = temp_dir("import-refuse");
    let store = Store::load_from(dir.join("sessions.json"));
    let mut data = store.snapshot();
    data.app = "Other".into();
    assert!(store.import_data(data.clone()).is_err());
    data.app = APP_DATA_APP.into();
    data.format = APP_DATA_FORMAT + 1;
    assert!(store.import_data(data.clone()).is_err());
    data.format = 0;
    assert!(store.import_data(data).is_err());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn data_files_are_recognised_by_extension_and_contents() {
    assert_eq!(APP_DATA_EXTENSION, "edgeterm");
    assert!(is_data_file_path(Path::new("backup.edgeterm")));
    assert!(is_data_file_path(Path::new("/tmp/A.EDGETERM")));
    assert!(!is_data_file_path(Path::new("backup.json")));
    assert!(!is_data_file_path(Path::new("edgeterm")));
    assert!(!is_data_file_path(Path::new("backup.edgeterm.json")));

    let dir = temp_dir("data-file");
    let store = Store::load_from(dir.join("sessions.json"));
    let mut ssh = profile(SessionKind::Ssh);
    ssh.auth = Some(AuthKind::Password);
    ssh.password = Some("hunter2".into());
    store.save(ssh).expect("save");
    let valid = serde_json::to_string(&store.snapshot()).expect("serialize");

    // Right contents, wrong name: refused before the file is even read.
    let json = dir.join("backup.json");
    std::fs::write(&json, &valid).expect("write json");
    let error = read_app_data(json.display().to_string()).expect_err("json refused");
    assert!(error.to_string().contains(".edgeterm"), "{error}");

    // Right name, wrong contents.
    let garbage = dir.join("garbage.edgeterm");
    std::fs::write(&garbage, "not json").expect("write garbage");
    assert!(read_app_data(garbage.display().to_string()).is_err());
    let foreign = dir.join("foreign.edgeterm");
    std::fs::write(&foreign, r#"{"app":"Other","format":1}"#).expect("write foreign");
    assert!(read_app_data(foreign.display().to_string()).is_err());
    let missing = dir.join("missing.edgeterm");
    assert!(read_app_data(missing.display().to_string()).is_err());

    // Right name and contents; a password smuggled into the file is dropped.
    let good = dir.join("backup.edgeterm");
    let smuggled = valid.replace("\"password\":null", "\"password\":\"x\"");
    assert_ne!(smuggled, valid, "the snapshot serialises an empty password");
    std::fs::write(&good, smuggled).expect("write");
    let data = read_app_data(good.display().to_string()).expect("read");
    assert_eq!(data.app, APP_DATA_APP);
    assert_eq!(data.profiles.len(), 1);
    assert!(data.profiles[0].password.is_none());

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn store_merges_and_persists_command_history() {
    let dir = temp_dir("history");
    let path = dir.join("sessions.json");
    let store = Store::load_from(path.clone());

    store.record_command("ls -la", "ssh:db:22").unwrap();
    store.record_command("ls -la", "ssh:db:22").unwrap();
    store
        .record_command("make test  ", "shell:/bin/zsh")
        .unwrap();
    store.record_command("   ", "shell:/bin/zsh").unwrap();

    let entries = store.list_command_history();
    assert_eq!(
        entries.len(),
        2,
        "duplicates merge, blank lines are dropped"
    );
    let ls = entries
        .iter()
        .find(|entry| entry.command == "ls -la")
        .expect("merged entry");
    assert_eq!(ls.count, 2);
    assert_eq!(ls.host, "ssh:db:22");
    assert!(
        entries.iter().any(|entry| entry.command == "make test"),
        "trailing whitespace is trimmed before storing"
    );

    let reloaded = Store::load_from(path.clone());
    assert_eq!(reloaded.list_command_history().len(), 2);

    reloaded.record_command("ls -la", "shell:/bin/zsh").unwrap();
    reloaded.delete_command_history("ls -la").unwrap();
    let remaining = Store::load_from(path).list_command_history();
    assert_eq!(
        remaining
            .iter()
            .map(|entry| entry.command.as_str())
            .collect::<Vec<_>>(),
        ["make test"],
        "deleting a command forgets it on every host, on disk too"
    );

    reloaded.clear_command_history().unwrap();
    assert!(reloaded.list_command_history().is_empty());

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn store_persists_secrets_separately_for_restart_reconnects() {
    let dir = temp_dir("secrets");
    let path = dir.join("sessions.json");
    let store = Store::load_from(path.clone());

    let mut p = profile(SessionKind::Ssh);
    p.host = Some("10.0.0.1".into());
    p.auth = Some(AuthKind::Password);
    p.password = Some("hunter2".into());
    let saved_password = store.save(p).expect("save password");

    let mut key_profile = profile(SessionKind::Ssh);
    key_profile.name = "key-server".into();
    key_profile.host = Some("10.0.0.2".into());
    key_profile.auth = Some(AuthKind::PublicKey);
    key_profile.passphrase = Some("open-sesame".into());
    let saved_key = store.save(key_profile).expect("save passphrase");

    let raw = std::fs::read_to_string(&path).expect("read profiles");
    assert!(
        !raw.contains("hunter2"),
        "password must not reach sessions.json"
    );
    assert!(
        !raw.contains("open-sesame"),
        "passphrase must not reach sessions.json"
    );
    assert!(
        saved_password.password.is_none(),
        "returned profile is redacted"
    );
    assert!(
        saved_key.passphrase.is_none(),
        "returned profile is redacted"
    );

    // Saving an edit made from the redacted profile list must keep the existing
    // credential instead of accidentally clearing it.
    let mut renamed = saved_password.clone();
    renamed.name = "renamed-server".into();
    store.save(renamed).expect("save redacted edit");

    // A fresh Store instance hydrates the app-local credentials without using
    // the OS credential vault, which models reopening after a restart.
    let reloaded = Store::load_from(path);
    assert_eq!(
        reloaded
            .get(&saved_password.id)
            .expect("read password")
            .and_then(|p| p.password),
        Some("hunter2".into())
    );
    assert_eq!(
        reloaded
            .get(&saved_key.id)
            .expect("read passphrase")
            .and_then(|p| p.passphrase),
        Some("open-sesame".into())
    );

    reloaded
        .delete(&saved_password.id)
        .expect("delete password");
    reloaded.delete(&saved_key.id).expect("delete passphrase");

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn store_persists_ftp_password_separately() {
    let dir = temp_dir("ftp-secrets");
    let path = dir.join("sessions.json");
    let store = Store::load_from(path.clone());

    let mut ftp = profile(SessionKind::Ftp);
    ftp.name = "file-server".into();
    ftp.host = Some("ftp.example.com".into());
    ftp.username = Some("uploader".into());
    ftp.password = Some("ftp-secret".into());
    let saved = store.save(ftp).expect("save ftp profile");

    let raw = std::fs::read_to_string(&path).expect("read profiles");
    assert!(!raw.contains("ftp-secret"));
    assert!(saved.password.is_none());

    let reloaded = Store::load_from(path);
    assert_eq!(
        reloaded
            .get(&saved.id)
            .expect("read ftp password")
            .and_then(|profile| profile.password),
        Some("ftp-secret".into())
    );

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn store_persists_sftp_secrets_like_ssh() {
    let dir = temp_dir("sftp-secrets");
    let path = dir.join("sessions.json");
    let store = Store::load_from(path.clone());

    // SFTP rides an SSH transport, so it stores credentials by auth kind like
    // SSH: a password for password auth, a passphrase for public-key auth.
    let mut password_profile = profile(SessionKind::Sftp);
    password_profile.name = "sftp-password".into();
    password_profile.host = Some("sftp.example.com".into());
    password_profile.username = Some("uploader".into());
    password_profile.auth = Some(AuthKind::Password);
    password_profile.password = Some("sftp-secret".into());
    let saved_password = store.save(password_profile).expect("save sftp password");

    let mut key_profile = profile(SessionKind::Sftp);
    key_profile.name = "sftp-key".into();
    key_profile.host = Some("sftp.example.com".into());
    key_profile.auth = Some(AuthKind::PublicKey);
    key_profile.passphrase = Some("sftp-passphrase".into());
    let saved_key = store.save(key_profile).expect("save sftp passphrase");

    let raw = std::fs::read_to_string(&path).expect("read profiles");
    assert!(!raw.contains("sftp-secret"));
    assert!(!raw.contains("sftp-passphrase"));
    assert!(saved_password.password.is_none());
    assert!(saved_key.passphrase.is_none());

    let reloaded = Store::load_from(path);
    assert_eq!(
        reloaded
            .get(&saved_password.id)
            .expect("read sftp password")
            .and_then(|profile| profile.password),
        Some("sftp-secret".into())
    );
    assert_eq!(
        reloaded
            .get(&saved_key.id)
            .expect("read sftp passphrase")
            .and_then(|profile| profile.passphrase),
        Some("sftp-passphrase".into())
    );

    std::fs::remove_dir_all(&dir).ok();
}

#[cfg(unix)]
#[test]
fn store_files_are_owner_readable_only() {
    use std::os::unix::fs::PermissionsExt;

    let dir = temp_dir("perms");
    let path = dir.join("sessions.json");
    let store = Store::load_from(path.clone());
    let mut saved = profile(SessionKind::Ssh);
    saved.password = Some("private".into());
    store.save(saved).expect("save");
    store
        .save_sender_command(SavedCommand {
            id: String::new(),
            name: "private tag".into(),
            text: "secret command".into(),
            ending: LineEnding::Lf,
            scope: CommandScope::Global,
            color: None,
        })
        .expect("save sender command");

    for file in [
        path,
        dir.join("credentials.json"),
        dir.join("sender_commands.json"),
    ] {
        let mode = std::fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "{} must be private", file.display());
    }

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn local_listing_reports_directories_and_sizes() {
    let dir = temp_dir("fs");
    std::fs::create_dir(dir.join("subdir")).unwrap();
    std::fs::write(dir.join("hello.txt"), b"0123456789").unwrap();

    let listing = fs_local::list(dir.to_str().unwrap()).expect("list");
    let names: Vec<&str> = listing.entries.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, vec!["subdir", "hello.txt"]);

    let file = &listing.entries[1];
    assert!(!file.is_dir);
    assert_eq!(file.size, 10);
    assert!(file.modified.is_some());

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn local_parent_walks_up_one_level() {
    assert_eq!(fs_local::parent_of("/home/lijian/notes"), "/home/lijian");
    // The root has no parent to walk to.
    assert_eq!(fs_local::parent_of("/"), "/");
}

#[test]
fn local_file_operations_are_non_recursive() {
    let dir = temp_dir("local-operations");
    let folder = dir.join("folder");
    fs_local::mkdir(folder.to_str().unwrap()).expect("create folder");

    let original = folder.join("original.txt");
    let renamed = folder.join("renamed.txt");
    std::fs::write(&original, b"data").unwrap();
    fs_local::rename(original.to_str().unwrap(), renamed.to_str().unwrap()).expect("rename file");

    assert!(
        fs_local::remove(folder.to_str().unwrap(), true).is_err(),
        "non-empty directories must never be removed recursively"
    );
    fs_local::remove(renamed.to_str().unwrap(), false).expect("remove file");
    fs_local::remove(folder.to_str().unwrap(), true).expect("remove empty folder");

    std::fs::remove_dir_all(&dir).ok();
}

#[tokio::test]
async fn zmodem_file_io_uses_bounded_chunks_and_preserves_offsets() {
    const CHUNK_SIZE: usize = 1024 * 1024;

    let dir = temp_dir("zmodem-file-io");
    let path = dir.join("payload.bin");
    let path_string = path.to_string_lossy().into_owned();
    zmodem_create_file(path_string.clone())
        .await
        .expect("create target");

    let first = vec![0x5a; CHUNK_SIZE];
    let second = vec![0xa5; 17];
    zmodem_write_chunk(path_string.clone(), 0, B64.encode(&first))
        .await
        .expect("write first chunk");
    zmodem_write_chunk(path_string.clone(), CHUNK_SIZE as u64, B64.encode(&second))
        .await
        .expect("write second chunk");
    zmodem_finish_file(path_string.clone(), (first.len() + second.len()) as u64)
        .await
        .expect("finish target");

    let info = zmodem_file_info(path_string.clone())
        .await
        .expect("read metadata");
    assert_eq!(info.name, "payload.bin");
    assert_eq!(info.size, (first.len() + second.len()) as u64);

    let encoded = zmodem_read_chunk(path_string.clone(), CHUNK_SIZE as u64, 17)
        .await
        .expect("read second chunk");
    assert_eq!(B64.decode(encoded).unwrap(), second);
    assert!(
        zmodem_read_chunk(path_string.clone(), 0, (CHUNK_SIZE + 1) as u32)
            .await
            .is_err(),
        "reads larger than the fixed application chunk must be rejected"
    );
    assert!(
        zmodem_write_chunk(path_string, 0, B64.encode(vec![0; CHUNK_SIZE + 1]))
            .await
            .is_err(),
        "writes larger than the fixed application chunk must be rejected"
    );

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn store_round_trips_session_groups_and_profile_membership() {
    let dir = temp_dir("groups");
    let path = dir.join("sessions.json");
    let store = Store::load_from(path.clone());

    let prod = store
        .save_group(group("  prod  ", SessionKind::Ssh, None))
        .expect("save group");
    assert!(!prod.id.is_empty());
    // Names are trimmed before they are stored.
    assert_eq!(prod.name, "prod");
    let eu = store
        .save_group(group("eu", SessionKind::Ssh, Some(&prod.id)))
        .expect("save nested group");

    let mut member = profile(SessionKind::Ssh);
    member.group_id = Some(eu.id.clone());
    let member = store.save(member).expect("save profile");
    assert_eq!(member.group_id.as_deref(), Some(eu.id.as_str()));

    // A profile of another kind cannot sit in an SSH group; it falls back to
    // its own kind root rather than being rejected or stranded.
    let mut stray = profile(SessionKind::Serial);
    stray.group_id = Some(eu.id.clone());
    let stray = store.save(stray).expect("save stray profile");
    assert_eq!(stray.group_id, None);

    // Everything survives a reload from disk.
    let reloaded = Store::load_from(path);
    let groups = reloaded.list_groups();
    assert_eq!(groups.len(), 2);
    assert!(groups
        .iter()
        .any(|g| g.id == eu.id && g.parent_id.as_deref() == Some(&*prod.id)));
    let saved = reloaded
        .list()
        .into_iter()
        .find(|p| p.id == member.id)
        .expect("member profile persisted");
    assert_eq!(saved.group_id.as_deref(), Some(eu.id.as_str()));

    // sessions.json itself stays a plain profile array for older builds.
    let raw = std::fs::read_to_string(dir.join("sessions.json")).expect("read sessions.json");
    assert!(raw.trim_start().starts_with('['));
    assert!(dir.join("session_groups.json").exists());

    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn ftp_and_sftp_share_one_group_namespace() {
    let dir = temp_dir("ftp-sftp-groups");
    let path = dir.join("sessions.json");
    let store = Store::load_from(path.clone());

    // A group in the shared "(S)FTP" section is stored under the canonical FTP
    // kind; it holds servers of either protocol.
    let servers = store
        .save_group(group("servers", SessionKind::Ftp, None))
        .expect("save (s)ftp group");

    let mut ftp = profile(SessionKind::Ftp);
    ftp.group_id = Some(servers.id.clone());
    let ftp = store.save(ftp).expect("save ftp member");
    assert_eq!(ftp.group_id.as_deref(), Some(servers.id.as_str()));

    // An SFTP profile joins the same FTP-category group instead of being
    // stranded — this is the shared-namespace behaviour.
    let mut sftp = profile(SessionKind::Sftp);
    sftp.group_id = Some(servers.id.clone());
    let sftp = store.save(sftp).expect("save sftp member");
    assert_eq!(sftp.group_id.as_deref(), Some(servers.id.as_str()));

    // A session of an unrelated category still cannot sit in that group.
    let mut ssh = profile(SessionKind::Ssh);
    ssh.group_id = Some(servers.id.clone());
    let ssh = store.save(ssh).expect("save ssh profile");
    assert_eq!(ssh.group_id, None);

    // Membership survives a reload from disk.
    let reloaded = Store::load_from(path);
    let saved_sftp = reloaded
        .list()
        .into_iter()
        .find(|p| p.id == sftp.id)
        .expect("sftp member persisted");
    assert_eq!(saved_sftp.group_id.as_deref(), Some(servers.id.as_str()));

    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn telnet_shares_the_ssh_groups_and_keeps_its_own_password() {
    let dir = temp_dir("telnet-groups");
    let path = dir.join("sessions.json");
    let store = Store::load_from(path.clone());

    let site = store
        .save_group(group("site", SessionKind::Ssh, None))
        .expect("save ssh group");

    let mut telnet = profile(SessionKind::Telnet);
    telnet.group_id = Some(site.id.clone());
    telnet.host = Some("switch.lan".into());
    // Typed at the login prompt for the user (issue #89), and kept with
    // the other secrets, never in sessions.json.
    telnet.password = Some("secret".into());
    let telnet = store.save(telnet).expect("save telnet member");
    assert_eq!(telnet.group_id.as_deref(), Some(site.id.as_str()));
    assert_eq!(telnet.address(), "switch.lan:23");
    assert_eq!(telnet.password, None);

    let saved = store.get(&telnet.id).expect("get").expect("telnet saved");
    assert_eq!(saved.password.as_deref(), Some("secret"));

    // Switching the protocol in the editor keeps the id; the password does
    // not follow, so it never goes out in clear where it was meant for SSH
    // or the other way round.
    let mut ssh = profile(SessionKind::Ssh);
    ssh.host = Some("router.lan".into());
    ssh.password = Some("ssh-secret".into());
    let ssh = store.save(ssh).expect("save ssh");
    let mut switched = ssh.clone();
    switched.kind = SessionKind::Telnet;
    let switched = store.save(switched).expect("switch to telnet");
    assert_eq!(
        store
            .get(&switched.id)
            .expect("get")
            .expect("saved")
            .password,
        None
    );
    let mut device = switched.clone();
    device.password = Some("telnet-secret".into());
    let device = store.save(device).expect("save telnet password");
    let mut back = device.clone();
    back.kind = SessionKind::Ssh;
    let back = store.save(back).expect("switch to ssh");
    assert_eq!(
        store.get(&back.id).expect("get").expect("saved").password,
        None
    );

    // A telnet profile is no SSH transport, so it can be neither a jump
    // host nor use one.
    let mut via_telnet = profile(SessionKind::Ssh);
    via_telnet.jump_profile_id = Some(telnet.id.clone());
    assert_eq!(
        store.save(via_telnet).expect("save ssh").jump_profile_id,
        None
    );

    let reloaded = Store::load_from(path);
    let persisted = reloaded
        .list()
        .into_iter()
        .find(|p| p.id == telnet.id)
        .expect("telnet persisted");
    assert_eq!(persisted.kind, SessionKind::Telnet);
    assert_eq!(persisted.group_id.as_deref(), Some(site.id.as_str()));

    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn store_rejects_invalid_group_shapes() {
    let dir = temp_dir("groups-invalid");
    let store = Store::load_from(dir.join("sessions.json"));

    assert!(store
        .save_group(group("   ", SessionKind::Ssh, None))
        .is_err());
    assert!(store
        .save_group(group("orphan", SessionKind::Ssh, Some("missing")))
        .is_err());

    let ssh = store
        .save_group(group("ssh", SessionKind::Ssh, None))
        .expect("save ssh group");
    // Groups nest only within one session kind.
    assert!(store
        .save_group(group("ftp", SessionKind::Ftp, Some(&ssh.id)))
        .is_err());

    let child = store
        .save_group(group("child", SessionKind::Ssh, Some(&ssh.id)))
        .expect("save child");
    // No cycles: neither self-parenting nor moving under a descendant.
    let mut looped = ssh.clone();
    looped.parent_id = Some(ssh.id.clone());
    assert!(store.save_group(looped).is_err());
    let mut looped = ssh.clone();
    looped.parent_id = Some(child.id.clone());
    assert!(store.save_group(looped).is_err());
    // A group keeps its kind for life.
    let mut switched = ssh.clone();
    switched.kind = SessionKind::Ftp;
    assert!(store.save_group(switched).is_err());

    // Renaming in place is fine and keeps the id.
    let mut renamed = child.clone();
    renamed.name = "renamed".into();
    let renamed = store.save_group(renamed).expect("rename");
    assert_eq!(renamed.id, child.id);
    assert_eq!(store.list_groups().len(), 2);

    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn deleting_a_group_removes_everything_in_it() {
    let dir = temp_dir("groups-delete");
    let path = dir.join("sessions.json");
    let store = Store::load_from(path.clone());

    let root = store
        .save_group(group("root", SessionKind::Ssh, None))
        .expect("root");
    let mid = store
        .save_group(group("mid", SessionKind::Ssh, Some(&root.id)))
        .expect("mid");
    let leaf = store
        .save_group(group("leaf", SessionKind::Ssh, Some(&mid.id)))
        .expect("leaf");
    let sibling = store
        .save_group(group("sibling", SessionKind::Ssh, Some(&root.id)))
        .expect("sibling");

    let mut in_mid = profile(SessionKind::Ssh);
    in_mid.group_id = Some(mid.id.clone());
    in_mid.auth = Some(AuthKind::Password);
    in_mid.password = Some("hunter2".into());
    let in_mid = store.save(in_mid).expect("save in_mid");
    let mut in_leaf = profile(SessionKind::Ssh);
    in_leaf.group_id = Some(leaf.id.clone());
    let in_leaf = store.save(in_leaf).expect("save in_leaf");
    let mut in_sibling = profile(SessionKind::Ssh);
    in_sibling.group_id = Some(sibling.id.clone());
    let in_sibling = store.save(in_sibling).expect("save in_sibling");

    let on_leaf = store
        .save_sender_command(scoped(
            "leaf",
            CommandScope::Group {
                id: leaf.id.clone(),
            },
        ))
        .expect("save on_leaf");
    let on_in_leaf = store
        .save_sender_command(scoped(
            "in_leaf",
            CommandScope::Profile {
                id: in_leaf.id.clone(),
            },
        ))
        .expect("save on_in_leaf");
    let on_sibling = store
        .save_sender_command(scoped(
            "sibling",
            CommandScope::Group {
                id: sibling.id.clone(),
            },
        ))
        .expect("save on_sibling");
    let everywhere = store
        .save_sender_command(command("everywhere", "ls"))
        .expect("save everywhere");

    store.delete_group(&mid.id).expect("delete mid");

    let remaining: Vec<String> = store.list_groups().into_iter().map(|g| g.id).collect();
    assert!(remaining.contains(&root.id));
    assert!(remaining.contains(&sibling.id));
    assert!(!remaining.contains(&mid.id));
    assert!(!remaining.contains(&leaf.id));

    // The direct member and the nested one are gone, credentials included;
    // the sibling's member is untouched.
    let profiles: Vec<String> = store.list().into_iter().map(|p| p.id).collect();
    assert!(!profiles.contains(&in_mid.id));
    assert!(!profiles.contains(&in_leaf.id));
    assert!(profiles.contains(&in_sibling.id));
    assert!(store.get(&in_mid.id).expect("get").is_none());
    assert!(!std::fs::read_to_string(dir.join("credentials.json"))
        .expect("credentials file")
        .contains("hunter2"));

    let commands: Vec<String> = store
        .list_sender_commands()
        .into_iter()
        .map(|c| c.id)
        .collect();
    assert!(!commands.contains(&on_leaf.id));
    assert!(!commands.contains(&on_in_leaf.id));
    assert!(commands.contains(&on_sibling.id));
    assert!(commands.contains(&everywhere.id));

    // Deleting the top-level group empties the tree, and the result is what
    // a fresh process reads back.
    store.delete_group(&root.id).expect("delete root");
    let reloaded = Store::load_from(path);
    assert!(reloaded.list_groups().is_empty());
    assert!(reloaded.list().is_empty());
    assert_eq!(
        reloaded
            .list_sender_commands()
            .into_iter()
            .map(|c| c.id)
            .collect::<Vec<_>>(),
        vec![everywhere.id]
    );

    // Unknown ids are a no-op rather than an error.
    reloaded.delete_group("nope").expect("delete unknown");

    std::fs::remove_dir_all(dir).ok();
}

fn password_profile(host: &str, password: &str) -> SessionProfile {
    let mut p = profile(SessionKind::Ssh);
    p.name = host.into();
    p.host = Some(host.into());
    p.username = Some("root".into());
    p.auth = Some(AuthKind::Password);
    p.password = Some(password.into());
    p
}

fn stored_password(store: &Store, id: &str) -> Option<String> {
    store.get(id).expect("get").and_then(|p| p.password)
}

#[test]
fn credentials_are_sealed_on_disk_and_readable_after_restart() {
    let dir = temp_dir("vault");
    let path = dir.join("sessions.json");
    let credentials_path = dir.join("credentials.json");
    let read_credentials = || std::fs::read_to_string(&credentials_path).expect("credentials");

    let store = Store::load_from(path.clone());
    let saved = store
        .save(password_profile("10.0.0.1", "s3cret"))
        .expect("save");
    let sealed = read_credentials();
    assert!(
        !sealed.contains("s3cret"),
        "the secret must not be on disk in clear"
    );
    assert!(sealed.contains("\"encrypted\": true"));
    assert_eq!(
        stored_password(&store, &saved.id).as_deref(),
        Some("s3cret")
    );

    // The same machine and account open it again without any prompt.
    let reloaded = Store::load_from(path.clone());
    assert_eq!(
        stored_password(&reloaded, &saved.id).as_deref(),
        Some("s3cret")
    );
    // Every write uses a fresh nonce.
    reloaded
        .save(password_profile("10.0.0.2", "other"))
        .expect("save");
    assert_ne!(read_credentials(), sealed);

    // A file written before sealing existed is sealed on first load.
    std::fs::write(
        &credentials_path,
        format!("{{\"{}\": {{\"password\": \"legacy\"}}}}", saved.id),
    )
    .expect("write legacy file");
    let upgraded = Store::load_from(path.clone());
    assert_eq!(
        stored_password(&upgraded, &saved.id).as_deref(),
        Some("legacy")
    );
    assert!(!read_credentials().contains("legacy"));

    // A file from another machine (a different salt stands in for a
    // different machine id) yields no secrets, does not crash, and is
    // replaced by the next save.
    let mut envelope: serde_json::Value =
        serde_json::from_str(&read_credentials()).expect("envelope json");
    envelope["salt"] = serde_json::Value::String(B64.encode([7u8; 16]));
    std::fs::write(&credentials_path, envelope.to_string()).expect("write foreign file");
    let foreign = Store::load_from(path.clone());
    assert_eq!(stored_password(&foreign, &saved.id), None);
    let mut renewed = password_profile("10.0.0.1", "again");
    renewed.id = saved.id.clone();
    foreign.save(renewed).expect("save after foreign file");
    assert_eq!(
        stored_password(&Store::load_from(path), &saved.id).as_deref(),
        Some("again")
    );

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn portable_mode_requires_a_data_directory_next_to_the_executable() {
    let dir = temp_dir("portable");

    assert_eq!(portable_data_dir_in(&dir), None);

    std::fs::write(dir.join("data"), b"").expect("write plain file");
    // A plain file named `data` is not the marker.
    assert_eq!(portable_data_dir_in(&dir), None);

    std::fs::remove_file(dir.join("data")).expect("remove file");
    std::fs::create_dir(dir.join("data")).expect("create data dir");
    assert_eq!(portable_data_dir_in(&dir), Some(dir.join("data")));

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn portable_webview_data_dir_stays_out_of_env_and_respects_user_overrides() {
    use std::ffi::OsStr;

    let data = Path::new("/portable/EdgeTerm/data");
    assert_eq!(crate::portable_webview_data_dir(None, None), None);
    assert_eq!(
        crate::portable_webview_data_dir(Some(data), None),
        Some(data.join("webview"))
    );
    assert_eq!(
        crate::portable_webview_data_dir(Some(data), Some(OsStr::new(""))),
        Some(data.join("webview"))
    );
    assert_eq!(
        crate::portable_webview_data_dir(Some(data), Some(OsStr::new(r"D:\Custom\WebView2"))),
        None
    );
}

#[test]
fn windows_webview_args_prevent_background_throttling_and_keep_wry_defaults() {
    let flags: Vec<&str> = crate::WINDOWS_WEBVIEW_ARGS.split_whitespace().collect();
    assert!(flags.contains(&"--disable-renderer-backgrounding"));
    assert!(flags.contains(&"--disable-background-timer-throttling"));
    assert!(
        !flags.contains(&"--disable-backgrounding-occluded-windows"),
        "native occlusion stays enabled so hidden windows do not spin rAF at 60 fps"
    );

    // Chromium only honours one `--disable-features=` switch, and wry drops
    // its built-in default when `additional_browser_args` is supplied.
    let disable_features: Vec<&str> = flags
        .iter()
        .copied()
        .filter_map(|flag| flag.strip_prefix("--disable-features="))
        .collect();
    assert_eq!(disable_features.len(), 1);
    let features: Vec<&str> = disable_features[0].split(',').collect();
    for required in [
        "msWebOOUI",
        "msPdfOOUI",
        "msSmartScreenProtection",
        "IntensiveWakeUpThrottling",
    ] {
        assert!(features.contains(&required), "missing {required}");
    }
    assert!(!features.contains(&"CalculateNativeWinOcclusion"));
}

#[test]
fn terminal_sizes_default_to_80x24_and_clamp_to_pty_bounds() {
    use crate::session::{clamp_terminal_size, initial_terminal_size, DEFAULT_COLS, DEFAULT_ROWS};

    assert_eq!(
        initial_terminal_size(None, None),
        (DEFAULT_COLS, DEFAULT_ROWS)
    );
    assert_eq!(
        initial_terminal_size(Some(120), None),
        (DEFAULT_COLS, DEFAULT_ROWS)
    );
    assert_eq!(
        initial_terminal_size(Some(0), Some(40)),
        (DEFAULT_COLS, DEFAULT_ROWS)
    );
    assert_eq!(initial_terminal_size(Some(132), Some(43)), (132, 43));
    assert_eq!(clamp_terminal_size(1, 0), (2, 1));
    assert_eq!(
        clamp_terminal_size(u16::MAX, u16::MAX),
        (i16::MAX as u16, i16::MAX as u16)
    );
}

#[test]
fn the_startup_theme_survives_a_restart_and_defaults_to_dark() {
    let dir = temp_dir("appearance");
    let path = dir.join("appearance.json");

    // Nothing saved yet, and an unreadable file, both mean the dark palette
    // the stylesheet starts from.
    assert_eq!(startup_theme_at(&path), Theme::Dark);
    std::fs::write(&path, b"not json").expect("write damaged file");
    assert_eq!(startup_theme_at(&path), Theme::Dark);

    save_startup_theme_at(&path, Theme::Light).expect("save light");
    assert_eq!(startup_theme_at(&path), Theme::Light);

    // The front end saves on every start, so a call that changes nothing
    // leaves the file alone: what is on disk is still the untouched original.
    std::fs::write(&path, br#"{"theme":"light","from":"a later build"}"#)
        .expect("write file with an unknown field");
    save_startup_theme_at(&path, Theme::Light).expect("save light again");
    assert!(std::fs::read_to_string(&path)
        .expect("read file")
        .contains("a later build"));

    save_startup_theme_at(&path, Theme::Dark).expect("save dark");
    assert_eq!(startup_theme_at(&path), Theme::Dark);

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_theme_is_stored_under_the_name_the_front_end_uses() {
    let dir = temp_dir("appearance-names");
    let path = dir.join("appearance.json");

    // The front end writes these ids to its own storage (`ThemeMode` in
    // src/types.ts) and sends them here, so the two spellings have to agree
    // or a serialX user's window opens in the wrong background colour.
    // Each step is a different theme from the one before, since a save that
    // changes nothing leaves the file alone.
    for (theme, name) in [
        (Theme::SerialxDark, "serialx-dark"),
        (Theme::SerialxLight, "serialx-light"),
        (Theme::Light, "light"),
        (Theme::Dark, "dark"),
    ] {
        save_startup_theme_at(&path, theme).expect("save theme");
        assert!(std::fs::read_to_string(&path)
            .expect("read file")
            .contains(&format!("\"{name}\"")));
        assert_eq!(startup_theme_at(&path), theme);
    }

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn the_window_size_survives_a_restart_beside_the_theme() {
    let dir = temp_dir("appearance-window");
    let path = dir.join("appearance.json");
    let size = WindowGeometry {
        width: 1280,
        height: 720,
        x: Some(-300),
        y: Some(50),
        ..Default::default()
    };

    // Nothing saved, a damaged file, and a file from a build that only
    // knew the theme all mean the configured size.
    assert_eq!(startup_window_at(&path), None);
    std::fs::write(&path, b"not json").expect("write damaged file");
    assert_eq!(startup_window_at(&path), None);
    std::fs::write(&path, br#"{"theme":"light"}"#).expect("write theme-only file");
    assert_eq!(startup_window_at(&path), None);
    assert_eq!(startup_theme_at(&path), Theme::Light);

    // The size joins the theme in the file without disturbing it, and the
    // theme's own save keeps the size.
    save_window_geometry_at(&path, size).expect("save size");
    assert_eq!(startup_window_at(&path), Some(size));
    assert_eq!(startup_theme_at(&path), Theme::Light);
    save_startup_theme_at(&path, Theme::Dark).expect("save dark");
    assert_eq!(startup_theme_at(&path), Theme::Dark);
    assert_eq!(startup_window_at(&path), Some(size));

    // Every launch reports the size it was created at: an unchanged save
    // leaves the file alone.
    std::fs::write(
        &path,
        br#"{"theme":"dark","window":{"width":1280,"height":720,"x":-300,"y":50},"from":"a later build"}"#,
    )
    .expect("write file with an unknown field");
    save_window_geometry_at(&path, size).expect("save size again");
    let raw = std::fs::read_to_string(&path).expect("read file");
    assert!(raw.contains("a later build"), "{raw}");

    // Maximized is remembered on top of the size it restores to.
    let maximized = WindowGeometry {
        maximized: true,
        ..size
    };
    save_window_geometry_at(&path, maximized).expect("save maximized");
    assert_eq!(startup_window_at(&path), Some(maximized));

    // An empty size (a hand-edited file) is no size at all.
    std::fs::write(
        &path,
        br#"{"theme":"dark","window":{"width":0,"height":600}}"#,
    )
    .expect("write empty size");
    assert_eq!(startup_window_at(&path), None);

    std::fs::remove_dir_all(&dir).ok();
}

// --- OpenSSH config import --------------------------------------------------

fn ssh_context(dir: &Path) -> ssh_config::Context {
    ssh_config::Context {
        home: Some(dir.to_path_buf()),
        ssh_dir: dir.join(".ssh"),
        local_user: "me".into(),
        default_identity: None,
    }
}

fn entry_named<'a>(entries: &'a [SshConfigEntry], alias: &str) -> &'a SshConfigEntry {
    entries
        .iter()
        .find(|entry| entry.alias == alias)
        .unwrap_or_else(|| panic!("alias {alias} was not parsed"))
}

#[test]
fn ssh_config_resolves_aliases_the_way_ssh_does() {
    let dir = temp_dir("ssh-config");
    let context = ssh_context(&dir);
    let text = r#"
# defaults first: the first value found wins, like ssh
Host *
  Port 2200

Host web "odd name" *.internal !bad.internal
  HostName web.example.com
  User deploy
  IdentityFile ~/.ssh/deploy_%r

Host web
  Port 22
  User ignored

Host bastion
    HostName=10.0.0.1
    User = gate

Host api
  HostName %h.example.com
  ProxyJump bastion, ops@10.0.0.2:2022

Match host web
  User never

Match all
  User fallback

Host odd-tokens
  ProxyJump none
"#;
    let entries = ssh_config::parse_text(text, &context);
    let aliases: Vec<&str> = entries.iter().map(|entry| entry.alias.as_str()).collect();
    assert_eq!(
        aliases,
        ["web", "odd name", "bastion", "api", "odd-tokens"],
        "one alias per concrete pattern, in file order; wildcards and negations name none"
    );

    let web = entry_named(&entries, "web");
    assert_eq!(web.host, "web.example.com");
    assert_eq!(
        web.port, 2200,
        "the Host * block above wins over the later Port"
    );
    assert_eq!(web.username, "deploy");
    assert_eq!(web.auth, AuthKind::PublicKey);
    assert_eq!(
        web.private_key_path.as_deref(),
        Some(dir.join(".ssh/deploy_deploy").to_str().unwrap()),
        "~ and %r are expanded"
    );

    let bastion = entry_named(&entries, "bastion");
    assert_eq!(
        bastion.host, "10.0.0.1",
        "Keyword=value is the same as Keyword value"
    );
    assert_eq!(bastion.username, "gate");
    assert_eq!(
        bastion.port, 2200,
        "the Host * block at the top shadows every later Port"
    );

    let api = entry_named(&entries, "api");
    assert_eq!(api.host, "api.example.com", "%h is the alias");
    assert_eq!(api.jumps, ["bastion", "ops@10.0.0.2:2022"]);

    let odd = entry_named(&entries, "odd-tokens");
    assert_eq!(
        odd.host, "odd-tokens",
        "an alias without HostName connects to itself"
    );
    assert!(odd.jumps.is_empty(), "ProxyJump none is no jump");
    assert_eq!(odd.username, "fallback", "Match all applies like Host *");
    assert_eq!(
        odd.auth,
        AuthKind::Password,
        "no key named and none on disk"
    );
}

#[test]
fn ssh_config_includes_files_in_place_and_offers_the_default_identity() {
    let dir = temp_dir("ssh-include");
    let ssh_dir = dir.join(".ssh");
    std::fs::create_dir_all(ssh_dir.join("config.d")).expect("mkdir");
    std::fs::write(
        ssh_dir.join("config.d/10-hosts"),
        "Host included\n  HostName inc.example.com\n",
    )
    .expect("write include");
    std::fs::write(ssh_dir.join("config.d/20-more"), "  Port 2020\nHost more\n").expect("write");
    std::fs::write(ssh_dir.join("id_ed25519"), "not really a key").expect("write key");

    let mut context = ssh_context(&dir);
    context.default_identity = Some(ssh_dir.join("id_ed25519").to_string_lossy().into_owned());
    let text = "Include config.d/* missing-file\n  User after\nHost top\n";
    let entries = ssh_config::parse_text(text, &context);
    let aliases: Vec<&str> = entries.iter().map(|entry| entry.alias.as_str()).collect();
    assert_eq!(aliases, ["included", "more", "top"]);

    let included = entry_named(&entries, "included");
    assert_eq!(included.host, "inc.example.com");
    assert_eq!(
        included.port, 2020,
        "a later included file continues the Host block the earlier one opened"
    );
    assert_eq!(
        included.auth,
        AuthKind::PublicKey,
        "a host that names no key gets the identity ssh would try"
    );
    assert_eq!(
        included.private_key_path.as_deref(),
        context.default_identity.as_deref()
    );
    let more = entry_named(&entries, "more");
    assert_eq!(
        more.username, "after",
        "lines after the Include extend its last block"
    );
    assert_eq!(more.port, 22);
}

#[test]
fn ssh_config_import_links_a_single_jump_host_and_updates_saved_sessions() {
    let dir = temp_dir("ssh-import");
    let store = Store::load_from(dir.join("sessions.json"));
    let context = ssh_context(&dir);
    let group = store
        .save_group(group("Imported", SessionKind::Ssh, None))
        .expect("save group");

    // A session saved by hand that the file also describes, by name.
    let mut by_hand = profile(SessionKind::Ssh);
    by_hand.name = "api".into();
    by_hand.host = Some("old.example.com".into());
    by_hand.username = Some("old".into());
    by_hand.auth = Some(AuthKind::Password);
    by_hand.password = Some("secret".into());
    by_hand.color = Some("#123456".into());
    let by_hand = store.save(by_hand).expect("save by hand");

    let text = "\
Host bastion
  HostName 10.0.0.1
  User gate
Host api
  HostName api.example.com
  User svc
  ProxyJump ops@10.0.0.2:2022
Host unrelated
  HostName nowhere
";
    let entries = ssh_config::parse_text(text, &context);
    let preview_existing: Vec<Option<String>> = {
        let preview = ssh_config::preview_entries(&store, entries.clone());
        preview
            .iter()
            .map(|entry| entry.existing_id.clone())
            .collect()
    };
    assert_eq!(
        preview_existing,
        [None, Some(by_hand.id.clone()), None],
        "the preview marks the saved session the alias would update"
    );

    let summary = ssh_config::import(
        &store,
        &entries,
        &["api".to_string()],
        Some(group.id.clone()),
        &context,
    )
    .expect("import");
    assert_eq!(
        (summary.added, summary.updated, summary.jump_hosts),
        (0, 1, 1),
        "api is updated and its single literal jump host gets a profile of its own"
    );
    assert!(summary.warnings.is_empty(), "{:?}", summary.warnings);

    let profiles = store.list();
    let names: Vec<&str> = profiles
        .iter()
        .map(|profile| profile.name.as_str())
        .collect();
    assert!(
        !names.contains(&"unrelated"),
        "unselected aliases stay out: {names:?}"
    );
    assert!(
        !names.contains(&"bastion"),
        "a host no selected session jumps through is not pulled in: {names:?}"
    );

    let api = store
        .get(&by_hand.id)
        .expect("get")
        .expect("api still saved");
    assert_eq!(api.host.as_deref(), Some("api.example.com"));
    assert_eq!(api.username.as_deref(), Some("svc"));
    assert_eq!(
        api.color.as_deref(),
        Some("#123456"),
        "what the file does not say stays"
    );
    assert_eq!(
        api.auth,
        Some(AuthKind::Password),
        "no key named: auth is left alone"
    );
    assert_eq!(
        api.password.as_deref(),
        Some("secret"),
        "and so is the stored password"
    );
    assert_eq!(api.group_id, None, "an updated session keeps its place");

    let literal = profiles
        .iter()
        .find(|profile| profile.name == "10.0.0.2")
        .expect("literal hop profile");
    assert_eq!(literal.port, Some(2022));
    assert_eq!(literal.username.as_deref(), Some("ops"));
    assert_eq!(literal.group_id.as_deref(), Some(group.id.as_str()));
    assert_eq!(
        api.jump_profile_id.as_deref(),
        Some(literal.id.as_str()),
        "api tunnels through its one jump host"
    );
    assert_eq!(literal.jump_profile_id, None);

    // Importing again changes nothing: the alias and its jump host match.
    let again = ssh_config::import(&store, &entries, &["api".to_string()], None, &context)
        .expect("import again");
    assert_eq!(
        (again.added, again.updated, again.jump_hosts),
        (0, 1, 0),
        "api updated in place; its literal jump host already exists"
    );
    assert_eq!(store.list().len(), 2, "just api and its one jump host");
}

#[test]
fn ssh_config_import_drops_a_multi_hop_proxy_jump() {
    // web reaches bastion directly; db names a two-hop chain. A per-session
    // jump host cannot hold a chain, and writing db's chain onto bastion would
    // reroute web too, so db's ProxyJump is dropped rather than guessed at.
    let dir = temp_dir("ssh-multi-hop");
    let store = Store::load_from(dir.join("sessions.json"));
    let context = ssh_context(&dir);
    let text = "\
Host bastion
  HostName 10.0.0.1
  User gate
Host web
  HostName web.internal
  ProxyJump bastion
Host db
  HostName db.internal
  ProxyJump entry.example.com,bastion
";
    let entries = ssh_config::parse_text(text, &context);
    let summary = ssh_config::import(
        &store,
        &entries,
        &["web".to_string(), "db".to_string()],
        None,
        &context,
    )
    .expect("import");
    assert_eq!(
        (summary.added, summary.jump_hosts, summary.jumps_ignored),
        (3, 0, 1),
        "web, db and the pulled-in bastion added; db's multi-hop jump is skipped"
    );
    assert_eq!(
        summary.warnings.len(),
        1,
        "db's multi-hop jump warns once: {:?}",
        summary.warnings
    );

    let profiles = store.list();
    let by_name = |name: &str| {
        profiles
            .iter()
            .find(|profile| profile.name == name)
            .unwrap_or_else(|| panic!("profile {name} missing"))
    };
    assert!(
        !profiles.iter().any(|p| p.name == "entry.example.com"),
        "a dropped chain pulls in none of its hosts"
    );
    let bastion = by_name("bastion");
    assert_eq!(
        bastion.jump_profile_id, None,
        "bastion keeps its direct path"
    );
    assert_eq!(
        by_name("web").jump_profile_id.as_deref(),
        Some(bastion.id.as_str()),
        "web still reaches its single jump host bastion"
    );
    assert_eq!(
        by_name("db").jump_profile_id,
        None,
        "db is saved as a plain session; its chain was left off"
    );
}
