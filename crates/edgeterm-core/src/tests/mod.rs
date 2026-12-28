//! Shared test helpers for the core crate's unit tests.

use crate::model::{SessionKind, SessionProfile};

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
        confirm_close: None,
        legacy_compat: false,
        auto_sftp: None,
        legacy_algorithms: false,
        lenient_key_encoding: false,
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
