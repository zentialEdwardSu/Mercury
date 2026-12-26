//! Preserve the error at the boundary that received it. Neither the UI's
//! translated message nor a later cleanup failure can reconstruct this data.
use serde::{Deserialize, Serialize};
use std::{error::Error, io};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(in crate::host) struct Failure {
    pub source: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub debug: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub causes: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub io_kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub os_code: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub peer_code: Option<u16>,
}

impl Failure {
    pub fn text(source: &'static str, message: impl Into<String>) -> Self {
        Self {
            source: source.into(),
            message: message.into(),
            debug: None,
            causes: Vec::new(),
            io_kind: None,
            os_code: None,
            peer_code: None,
        }
    }

    pub fn capture(source: &'static str, error: &(dyn Error + 'static)) -> Self {
        let mut failure = Self::text(source, error.to_string());
        failure.debug = Some(format!("{error:?}"));
        let mut current = error;
        loop {
            if let Some(io) = current.downcast_ref::<io::Error>() {
                failure.io_kind = Some(format!("{:?}", io.kind()));
                failure.os_code = io.raw_os_error().or(failure.os_code);
            }
            if let Some(peer_runtime::Error::Rejected { code, .. }) = current.downcast_ref() {
                failure.peer_code = Some(*code);
            }
            let Some(next) = current.source() else { break };
            failure.causes.push(next.to_string());
            current = next;
        }
        failure
    }
}
