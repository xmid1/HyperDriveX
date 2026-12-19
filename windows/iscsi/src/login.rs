//! iSCSI Login Phase state machine (RFC 7143 section 6.3 and section 11.12).

use crate::pdu::{
    get_u16, get_u32, login_response, LoginResponseHeader, Pdu, FLAG_CONTINUE, FLAG_TRANSIT,
    OP_LOGIN_REQUEST, STAGE_FULL_FEATURE, STAGE_OPERATIONAL, STAGE_SECURITY,
};
use crate::text::{
    encode_owned_pairs, find_last, is_reserved_proposal, parse_bool, parse_text_pairs, parse_u32,
    split_list, TextPair,
};

/// Target portal group tag announced during login.
pub const TARGET_PORTAL_GROUP_TAG: u16 = 1;
/// Maximum data segment length this target can receive.
pub const TARGET_MRDSL: u32 = 65536;
/// Default initiator MaxRecvDataSegmentLength (RFC 7143 section 13.12).
pub const DEFAULT_INITIATOR_MRDSL: u32 = 8192;
/// Session-wide CmdSN window width (`MaxCmdSN - ExpCmdSN + 1`).
pub const CMD_WINDOW: u32 = 128;
/// Maximum number of Login Requests accepted in one Login Phase.
pub const MAX_LOGIN_REQUESTS: u32 = 32;
/// Maximum accumulated login text bytes.
pub const MAX_LOGIN_TEXT_BYTES: usize = 65536;
/// Nonzero TSIH returned in the final Login Response.
const SESSION_TSIH: u16 = 1;

/// Session type negotiated at login.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionType {
    Normal,
    Discovery,
}

/// Negotiated session/connection parameters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionParams {
    pub session_type: SessionType,
    pub initiator_name: String,
    pub target_name: String,
    pub header_digest: bool,
    pub data_digest: bool,
    pub initial_r2t: bool,
    pub immediate_data: bool,
    pub data_pdu_in_order: bool,
    pub data_sequence_in_order: bool,
    pub max_burst_length: u32,
    pub first_burst_length: u32,
    pub max_outstanding_r2t: u16,
    pub default_time2wait: u16,
    pub default_time2retain: u16,
    pub error_recovery_level: u8,
    pub max_connections: u16,
    pub initiator_mrdsl: u32,
    pub target_mrdsl: u32,
    pub task_reporting_rfc3720: bool,
    pub iscsi_protocol_level_1: bool,
}

impl Default for SessionParams {
    fn default() -> Self {
        Self {
            session_type: SessionType::Normal,
            initiator_name: String::new(),
            target_name: String::new(),
            header_digest: false,
            data_digest: false,
            initial_r2t: true,
            immediate_data: true,
            data_pdu_in_order: true,
            data_sequence_in_order: true,
            max_burst_length: 262_144,
            first_burst_length: 65_536,
            max_outstanding_r2t: 1,
            default_time2wait: 2,
            default_time2retain: 20,
            error_recovery_level: 0,
            max_connections: 1,
            initiator_mrdsl: DEFAULT_INITIATOR_MRDSL,
            target_mrdsl: TARGET_MRDSL,
            task_reporting_rfc3720: false,
            iscsi_protocol_level_1: false,
        }
    }
}

/// Result of handling one Login Request PDU.
#[derive(Clone, Debug)]
pub struct LoginReply {
    /// Login Response PDU to send (never digested during the Login Phase).
    pub pdu: Pdu,
    /// Whether the target must close the TCP connection after sending.
    pub close: bool,
    /// Whether login completed successfully and Full Feature Phase begins.
    pub complete: bool,
    /// Negotiated parameters, present only when `complete` is true.
    pub params: Option<SessionParams>,
}

#[derive(Clone, Copy, Debug)]
struct FirstRequest {
    itt: u32,
    isid: [u8; 6],
    cid: u16,
}

/// Login Phase state for a single connection.
#[derive(Debug)]
pub struct LoginState {
    target_name: String,
    params: SessionParams,
    stat_sn: u32,
    login_cmd_sn: u32,
    requests: u32,
    accumulated: Vec<u8>,
    first: Option<FirstRequest>,
    stage: u8,
    complete: bool,
    tpg_tag_sent: bool,
    mrdsl_sent: bool,
    initiator_name_seen: bool,
    target_name_seen: bool,
    session_type_set: bool,
}

impl LoginState {
    /// Creates login state for a target with the given IQN.
    #[must_use]
    pub fn new(target_name: impl Into<String>) -> Self {
        Self {
            target_name: target_name.into(),
            params: SessionParams::default(),
            stat_sn: 0,
            login_cmd_sn: 0,
            requests: 0,
            accumulated: Vec::new(),
            first: None,
            stage: STAGE_SECURITY,
            complete: false,
            tpg_tag_sent: false,
            mrdsl_sent: false,
            initiator_name_seen: false,
            target_name_seen: false,
            session_type_set: false,
        }
    }

    /// Returns the negotiated parameters so far (used by unit tests).
    #[cfg(test)]
    #[must_use]
    pub fn params(&self) -> &SessionParams {
        &self.params
    }

    /// Returns the CmdSN carried by the leading Login Request.
    #[must_use]
    pub fn login_cmd_sn(&self) -> u32 {
        self.login_cmd_sn
    }

    /// Returns the next StatSN the target will use.
    #[must_use]
    pub fn next_stat_sn(&self) -> u32 {
        self.stat_sn
    }

    fn error_reply(&self, itt: u32, isid: [u8; 6], csg: u8, detail: u8) -> LoginReply {
        let pdu = login_response(
            LoginResponseHeader {
                itt,
                isid,
                tsih: 0,
                stat_sn: 0,
                exp_cmd_sn: 0,
                max_cmd_sn: 0,
                version_max: 0,
                version_active: 0,
                csg: csg & 0x03,
                nsg: 0,
                transit: false,
                continue_flag: false,
                status_class: 0x02,
                status_detail: detail,
            },
            &[],
        );
        LoginReply {
            pdu,
            close: true,
            complete: false,
            params: None,
        }
    }

    /// Handles one Login Request PDU (which may span several PDUs with C=1).
    #[must_use]
    pub fn handle(&mut self, pdu: &Pdu) -> LoginReply {
        match self.handle_inner(pdu) {
            Ok(reply) => reply,
            Err(detail) => {
                let itt = get_u32(&pdu.bhs, 16);
                let mut isid = [0_u8; 6];
                isid.copy_from_slice(&pdu.bhs[8..14]);
                let csg = (pdu.bhs[1] >> 2) & 0x03;
                self.error_reply(itt, isid, csg, detail)
            }
        }
    }

    #[allow(clippy::too_many_lines)]
    fn handle_inner(&mut self, pdu: &Pdu) -> Result<LoginReply, u8> {
        if pdu.opcode() != OP_LOGIN_REQUEST {
            return Err(0x00);
        }
        let bhs = &pdu.bhs;
        let flags = bhs[1];
        let transit = flags & FLAG_TRANSIT != 0;
        let cont = flags & FLAG_CONTINUE != 0;
        let csg = (flags >> 2) & 0x03;
        let nsg = flags & 0x03;
        let version_max = bhs[2];
        let version_min = bhs[3];
        let mut isid = [0_u8; 6];
        isid.copy_from_slice(&bhs[8..14]);
        let tsih = get_u16(bhs, 14);
        let itt = get_u32(bhs, 16);
        let cid = get_u16(bhs, 20);
        let cmd_sn = get_u32(bhs, 24);

        self.requests = self.requests.saturating_add(1);
        if self.requests > MAX_LOGIN_REQUESTS {
            return Err(0x0b);
        }
        match self.first {
            None => {
                self.first = Some(FirstRequest { itt, isid, cid });
                self.login_cmd_sn = cmd_sn;
            }
            Some(first) => {
                if first.itt != itt || first.isid != isid || first.cid != cid {
                    return Err(0x0b);
                }
            }
        }
        if tsih != 0 {
            return Err(0x0a);
        }
        if version_min > 0 || version_min > version_max {
            return Err(0x05);
        }
        if !matches!(csg, STAGE_SECURITY | STAGE_OPERATIONAL) {
            return Err(0x0b);
        }
        if !matches!(nsg, STAGE_SECURITY | STAGE_OPERATIONAL | STAGE_FULL_FEATURE) {
            return Err(0x0b);
        }
        if self.stage == STAGE_OPERATIONAL && csg == STAGE_SECURITY {
            return Err(0x0b);
        }
        if transit && (cont || nsg <= csg || nsg == STAGE_SECURITY) {
            return Err(0x0b);
        }
        if self.accumulated.len() + pdu.data.len() > MAX_LOGIN_TEXT_BYTES {
            return Err(0x0b);
        }
        self.accumulated.extend_from_slice(&pdu.data);

        if cont {
            if csg == STAGE_OPERATIONAL {
                self.stage = STAGE_OPERATIONAL;
            }
            let response = self.success_pdu(itt, isid, csg, STAGE_SECURITY, false, 0, &[]);
            return Ok(LoginReply {
                pdu: response,
                close: false,
                complete: false,
                params: None,
            });
        }

        let text_bytes = std::mem::take(&mut self.accumulated);
        let pairs = parse_text_pairs(&text_bytes, true).map_err(|_| 0x0b)?;
        self.process_exchange(&pairs, csg, nsg, transit, itt, isid)
    }

    #[allow(clippy::too_many_lines)]
    fn process_exchange(
        &mut self,
        pairs: &[TextPair],
        csg: u8,
        nsg: u8,
        transit: bool,
        itt: u32,
        isid: [u8; 6],
    ) -> Result<LoginReply, u8> {
        if pairs.iter().any(|pair| is_reserved_proposal(&pair.value)) {
            return Err(0x00);
        }

        // Session-level declarative keys.
        if let Some(name) = find_last(pairs, "InitiatorName") {
            if name.is_empty() {
                return Err(0x07);
            }
            if name.len() > 223 || !name.bytes().all(|byte| byte.is_ascii_graphic()) {
                return Err(0x00);
            }
            self.params.initiator_name = name.to_owned();
            self.initiator_name_seen = true;
        } else if !self.initiator_name_seen {
            return Err(0x07);
        }

        if let Some(value) = find_last(pairs, "SessionType") {
            let new_type = if value.eq_ignore_ascii_case("Normal") {
                SessionType::Normal
            } else if value.eq_ignore_ascii_case("Discovery") {
                SessionType::Discovery
            } else {
                return Err(0x09);
            };
            if self.session_type_set && new_type != self.params.session_type {
                return Err(0x0b);
            }
            self.params.session_type = new_type;
        }

        if let Some(target) = find_last(pairs, "TargetName") {
            if !target.eq_ignore_ascii_case(&self.target_name) {
                return Err(0x03);
            }
            self.params.target_name = target.to_owned();
            self.target_name_seen = true;
        } else if self.params.session_type == SessionType::Normal && !self.target_name_seen {
            return Err(0x07);
        }

        if let Some(value) = find_last(pairs, "MaxRecvDataSegmentLength") {
            if let Some(parsed) = parse_u32(value) {
                if (512..=16_777_215).contains(&parsed) {
                    self.params.initiator_mrdsl = parsed;
                }
            }
        }

        // Collapse duplicate keys case-insensitively; the last value wins.
        let mut unique: Vec<(String, String)> = Vec::new();
        for pair in pairs {
            if let Some(slot) = unique
                .iter_mut()
                .find(|(key, _)| key.eq_ignore_ascii_case(&pair.key))
            {
                slot.1.clone_from(&pair.value);
            } else {
                unique.push((pair.key.clone(), pair.value.clone()));
            }
        }

        let answers = negotiate_keys(&unique, pairs, &mut self.params)?;

        let mut response_pairs: Vec<(String, String)> = Vec::new();
        if !self.tpg_tag_sent {
            response_pairs.push((
                "TargetPortalGroupTag".to_owned(),
                TARGET_PORTAL_GROUP_TAG.to_string(),
            ));
            self.tpg_tag_sent = true;
        }
        if !self.mrdsl_sent && (csg == STAGE_OPERATIONAL || nsg == STAGE_FULL_FEATURE) {
            response_pairs.push((
                "MaxRecvDataSegmentLength".to_owned(),
                TARGET_MRDSL.to_string(),
            ));
            self.mrdsl_sent = true;
        }
        response_pairs.extend(answers);
        let data = encode_owned_pairs(&response_pairs);

        if self.params.session_type == SessionType::Discovery {
            self.params.max_connections = 1;
            self.params.error_recovery_level = 0;
        }
        self.initiator_name_seen = true;
        self.session_type_set = true;
        if csg == STAGE_OPERATIONAL {
            self.stage = STAGE_OPERATIONAL;
        }

        let final_login = transit && nsg == STAGE_FULL_FEATURE;
        let response_nsg = if transit { nsg } else { STAGE_SECURITY };
        if transit && nsg == STAGE_OPERATIONAL {
            self.stage = STAGE_OPERATIONAL;
        }
        let tsih = if final_login { SESSION_TSIH } else { 0 };
        let response = self.success_pdu(itt, isid, csg, response_nsg, transit, tsih, &data);
        if final_login {
            self.complete = true;
            return Ok(LoginReply {
                pdu: response,
                close: false,
                complete: true,
                params: Some(self.params.clone()),
            });
        }
        Ok(LoginReply {
            pdu: response,
            close: false,
            complete: false,
            params: None,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn success_pdu(
        &mut self,
        itt: u32,
        isid: [u8; 6],
        csg: u8,
        nsg: u8,
        transit: bool,
        tsih: u16,
        data: &[u8],
    ) -> Pdu {
        let stat_sn = self.stat_sn;
        self.stat_sn = self.stat_sn.wrapping_add(1);
        let exp_cmd_sn = self.login_cmd_sn;
        let max_cmd_sn = exp_cmd_sn.wrapping_add(CMD_WINDOW - 1);
        login_response(
            LoginResponseHeader {
                itt,
                isid,
                tsih,
                stat_sn,
                exp_cmd_sn,
                max_cmd_sn,
                version_max: 0,
                version_active: 0,
                csg,
                nsg,
                transit,
                continue_flag: false,
                status_class: 0,
                status_detail: 0,
            },
            data,
        )
    }
}

fn pick_digest(value: &str) -> Option<bool> {
    for item in split_list(value) {
        if item.eq_ignore_ascii_case("None") {
            return Some(false);
        }
        if item.eq_ignore_ascii_case("CRC32C") {
            return Some(true);
        }
    }
    None
}

#[allow(clippy::too_many_lines)]
fn negotiate_keys(
    unique: &[(String, String)],
    raw_pairs: &[TextPair],
    params: &mut SessionParams,
) -> Result<Vec<(String, String)>, u8> {
    // FirstBurstLength uses the newly negotiated MaxBurstLength if offered.
    let mut effective_max_burst = params.max_burst_length;
    if let Some(value) = find_last(raw_pairs, "MaxBurstLength") {
        if let Some(parsed) = parse_u32(value) {
            if (512..=16_777_215).contains(&parsed) {
                effective_max_burst = parsed.min(262_144);
            }
        }
    }

    let mut answers: Vec<(String, String)> = Vec::new();
    for (raw_key, value) in unique {
        let lower = raw_key.to_ascii_lowercase();
        let (key, answer) = match lower.as_str() {
            "initiatorname"
            | "targetname"
            | "sessiontype"
            | "maxrecvdatasegmentlength"
            | "x#nodearchitecture" => continue,
            "authmethod" => {
                if split_list(value)
                    .iter()
                    .any(|item| item.eq_ignore_ascii_case("None"))
                {
                    ("AuthMethod", "None".to_owned())
                } else {
                    return Err(0x01);
                }
            }
            "headerdigest" => match pick_digest(value) {
                Some(true) => {
                    params.header_digest = true;
                    ("HeaderDigest", "CRC32C".to_owned())
                }
                Some(false) => {
                    params.header_digest = false;
                    ("HeaderDigest", "None".to_owned())
                }
                None => ("HeaderDigest", "Reject".to_owned()),
            },
            "datadigest" => match pick_digest(value) {
                Some(true) => {
                    params.data_digest = true;
                    ("DataDigest", "CRC32C".to_owned())
                }
                Some(false) => {
                    params.data_digest = false;
                    ("DataDigest", "None".to_owned())
                }
                None => ("DataDigest", "Reject".to_owned()),
            },
            "initialr2t" => {
                if parse_bool(value).is_some() {
                    params.initial_r2t = true;
                    ("InitialR2T", "Yes".to_owned())
                } else {
                    ("InitialR2T", "Reject".to_owned())
                }
            }
            "immediatedata" => match parse_bool(value) {
                Some(offered) => {
                    params.immediate_data = offered;
                    (
                        "ImmediateData",
                        if offered { "Yes" } else { "No" }.to_owned(),
                    )
                }
                None => ("ImmediateData", "Reject".to_owned()),
            },
            "datapduinorder" => {
                if parse_bool(value).is_some() {
                    params.data_pdu_in_order = true;
                    ("DataPDUInOrder", "Yes".to_owned())
                } else {
                    ("DataPDUInOrder", "Reject".to_owned())
                }
            }
            "datasequenceinorder" => {
                if parse_bool(value).is_some() {
                    params.data_sequence_in_order = true;
                    ("DataSequenceInOrder", "Yes".to_owned())
                } else {
                    ("DataSequenceInOrder", "Reject".to_owned())
                }
            }
            "maxburstlength" => match parse_u32(value) {
                Some(parsed) if (512..=16_777_215).contains(&parsed) => {
                    let result = parsed.min(262_144);
                    params.max_burst_length = result;
                    ("MaxBurstLength", result.to_string())
                }
                _ => ("MaxBurstLength", "Reject".to_owned()),
            },
            "firstburstlength" => match parse_u32(value) {
                Some(parsed) if (512..=16_777_215).contains(&parsed) => {
                    let result = parsed.min(65_536).min(effective_max_burst);
                    params.first_burst_length = result;
                    ("FirstBurstLength", result.to_string())
                }
                _ => ("FirstBurstLength", "Reject".to_owned()),
            },
            "maxoutstandingr2t" => match parse_u32(value) {
                Some(parsed) if (1..=65_535).contains(&parsed) => {
                    params.max_outstanding_r2t = 1;
                    ("MaxOutstandingR2T", "1".to_owned())
                }
                _ => ("MaxOutstandingR2T", "Reject".to_owned()),
            },
            "defaulttime2wait" => match parse_u32(value) {
                Some(parsed) if parsed <= 3600 => {
                    let result = parsed.max(2) as u16;
                    params.default_time2wait = result;
                    ("DefaultTime2Wait", result.to_string())
                }
                _ => ("DefaultTime2Wait", "Reject".to_owned()),
            },
            "defaulttime2retain" => match parse_u32(value) {
                Some(parsed) if parsed <= 3600 => {
                    let result = parsed.min(20) as u16;
                    params.default_time2retain = result;
                    ("DefaultTime2Retain", result.to_string())
                }
                _ => ("DefaultTime2Retain", "Reject".to_owned()),
            },
            "errorrecoverylevel" => match parse_u32(value) {
                Some(parsed) if parsed <= 2 => {
                    params.error_recovery_level = 0;
                    ("ErrorRecoveryLevel", "0".to_owned())
                }
                _ => ("ErrorRecoveryLevel", "Reject".to_owned()),
            },
            "maxconnections" => match parse_u32(value) {
                Some(parsed) if (1..=65_535).contains(&parsed) => {
                    params.max_connections = 1;
                    ("MaxConnections", "1".to_owned())
                }
                _ => ("MaxConnections", "Reject".to_owned()),
            },
            "taskreporting" => {
                if split_list(value)
                    .iter()
                    .any(|item| item.eq_ignore_ascii_case("RFC3720"))
                {
                    params.task_reporting_rfc3720 = true;
                    ("TaskReporting", "RFC3720".to_owned())
                } else {
                    ("TaskReporting", "Reject".to_owned())
                }
            }
            "iscsiprotocollevel" => {
                if value == "1" {
                    params.iscsi_protocol_level_1 = true;
                    ("iSCSIProtocolLevel", "1".to_owned())
                } else {
                    ("iSCSIProtocolLevel", "Reject".to_owned())
                }
            }
            "ifmarker" | "ofmarker" | "ifmarkint" | "ofmarkint" => {
                (raw_key.as_str(), "Reject".to_owned())
            }
            other if other.starts_with("chap_") => (raw_key.as_str(), "Irrelevant".to_owned()),
            _ => (raw_key.as_str(), "NotUnderstood".to_owned()),
        };
        answers.push((key.to_owned(), answer));
    }
    Ok(answers)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use crate::pdu::{login_request, FLAG_CONTINUE, FLAG_TRANSIT};
    use crate::text::parse_text_pairs;

    const TARGET: &str = "iqn.2026-01.local.hyperdrive:disk0";
    const ISID: [u8; 6] = [0, 2, 0x3D, 0, 0, 0];

    fn request(itt: u32, csg: u8, nsg: u8, transit: bool, continue_flag: bool, text: &str) -> Pdu {
        login_request(
            itt,
            ISID,
            0,
            0,
            1,
            0,
            0,
            0,
            csg,
            nsg,
            transit,
            continue_flag,
            text.as_bytes(),
        )
    }

    fn reply_text(pdu: &Pdu) -> Vec<TextPair> {
        parse_text_pairs(&pdu.data, true).unwrap()
    }

    fn reply_value(pdu: &Pdu, key: &str) -> Option<String> {
        find_last(&reply_text(pdu), key).map(str::to_owned)
    }

    fn assert_login_error(reply: &LoginReply, detail: u8) {
        assert!(reply.close);
        assert!(!reply.complete);
        assert!(reply.params.is_none());
        assert_eq!(reply.pdu.bhs[36], 0x02);
        assert_eq!(reply.pdu.bhs[37], detail);
        assert_eq!(reply.pdu.bhs[1] & FLAG_TRANSIT, 0);
        assert!(reply.pdu.data.is_empty());
    }

    fn windows_login_text() -> String {
        format!(
            "InitiatorName=iqn.1991-05.com.microsoft:test\0\
             TargetName={TARGET}\0\
             SessionType=Normal\0\
             HeaderDigest=CRC32C,None\0\
             DataDigest=CRC32C,None\0\
             InitialR2T=No\0\
             ImmediateData=Yes\0\
             MaxBurstLength=16777215\0\
             FirstBurstLength=65536\0\
             DefaultTime2Wait=2\0\
             DefaultTime2Retain=20\0\
             MaxOutstandingR2T=1\0\
             DataPDUInOrder=Yes\0\
             DataSequenceInOrder=Yes\0\
             ErrorRecoveryLevel=0\0\
             MaxConnections=1\0\
             TaskReporting=RFC3720,ResponseFence\0\
             iSCSIProtocolLevel=1\0"
        )
    }

    #[test]
    fn direct_operational_final_login() {
        let mut state = LoginState::new(TARGET);
        let reply = state.handle(&request(
            0x55,
            STAGE_OPERATIONAL,
            STAGE_FULL_FEATURE,
            true,
            false,
            &windows_login_text(),
        ));
        assert!(!reply.close);
        assert!(reply.complete);
        let pdu = &reply.pdu;
        assert_eq!(pdu.opcode(), 0x23);
        assert_eq!(pdu.bhs[1], FLAG_TRANSIT | (1 << 2) | 3);
        assert_eq!(pdu.bhs[2], 0);
        assert_eq!(pdu.bhs[3], 0);
        assert_eq!(get_u16(&pdu.bhs, 14), SESSION_TSIH);
        assert_eq!(get_u32(&pdu.bhs, 16), 0x55);
        assert_eq!(get_u32(&pdu.bhs, 24), 0);
        assert_eq!(get_u32(&pdu.bhs, 28), 1);
        assert_eq!(get_u32(&pdu.bhs, 32), 128);
        assert_eq!(pdu.bhs[36], 0);
        assert_eq!(pdu.bhs[37], 0);

        assert_eq!(
            reply_value(pdu, "TargetPortalGroupTag").as_deref(),
            Some("1")
        );
        assert_eq!(
            reply_value(pdu, "MaxRecvDataSegmentLength").as_deref(),
            Some("65536")
        );
        assert_eq!(reply_value(pdu, "HeaderDigest").as_deref(), Some("CRC32C"));
        assert_eq!(reply_value(pdu, "DataDigest").as_deref(), Some("CRC32C"));
        assert_eq!(reply_value(pdu, "InitialR2T").as_deref(), Some("Yes"));
        assert_eq!(reply_value(pdu, "ImmediateData").as_deref(), Some("Yes"));
        assert_eq!(
            reply_value(pdu, "MaxBurstLength").as_deref(),
            Some("262144")
        );
        assert_eq!(
            reply_value(pdu, "FirstBurstLength").as_deref(),
            Some("65536")
        );
        assert_eq!(reply_value(pdu, "ErrorRecoveryLevel").as_deref(), Some("0"));
        assert_eq!(
            reply_value(pdu, "TaskReporting").as_deref(),
            Some("RFC3720")
        );
        assert_eq!(reply_value(pdu, "iSCSIProtocolLevel").as_deref(), Some("1"));
        assert_eq!(reply_value(pdu, "InitiatorName"), None);
        assert_eq!(reply_value(pdu, "TargetName"), None);

        let params = reply.params.unwrap();
        assert_eq!(params.session_type, SessionType::Normal);
        assert!(params.header_digest);
        assert!(params.data_digest);
        assert!(params.initial_r2t);
        assert!(params.immediate_data);
        assert_eq!(params.max_burst_length, 262_144);
        assert_eq!(params.first_burst_length, 65_536);
        assert_eq!(params.initiator_mrdsl, 8192);
        assert_eq!(params.target_mrdsl, 65536);
        assert_eq!(state.login_cmd_sn(), 1);
        assert_eq!(state.next_stat_sn(), 1);
    }

    #[test]
    fn two_stage_login_with_security_transition() {
        let mut state = LoginState::new(TARGET);
        let security = format!(
            "InitiatorName=iqn.1991-05.com.microsoft:test\0TargetName={TARGET}\0\
             SessionType=Normal\0AuthMethod=None\0HeaderDigest=None\0DataDigest=None\0"
        );
        let first = state.handle(&request(
            7,
            STAGE_SECURITY,
            STAGE_OPERATIONAL,
            true,
            false,
            &security,
        ));
        assert!(!first.close);
        assert!(!first.complete);
        assert_eq!(first.pdu.bhs[1], FLAG_TRANSIT | 1);
        assert_eq!(get_u16(&first.pdu.bhs, 14), 0);
        assert_eq!(
            reply_value(&first.pdu, "TargetPortalGroupTag").as_deref(),
            Some("1")
        );
        assert_eq!(reply_value(&first.pdu, "MaxRecvDataSegmentLength"), None);
        assert_eq!(
            reply_value(&first.pdu, "AuthMethod").as_deref(),
            Some("None")
        );
        assert_eq!(
            reply_value(&first.pdu, "HeaderDigest").as_deref(),
            Some("None")
        );

        let status = login_request(
            7,
            ISID,
            0,
            0,
            1,
            1,
            0,
            0,
            STAGE_OPERATIONAL,
            STAGE_OPERATIONAL,
            false,
            false,
            b"InitialR2T=Yes\0",
        );
        let second = state.handle(&status);
        assert!(!second.complete);
        assert_eq!(second.pdu.bhs[1], 1 << 2);
        assert_eq!(reply_value(&second.pdu, "TargetPortalGroupTag"), None);
        assert_eq!(
            reply_value(&second.pdu, "MaxRecvDataSegmentLength").as_deref(),
            Some("65536")
        );
        assert_eq!(
            reply_value(&second.pdu, "InitialR2T").as_deref(),
            Some("Yes")
        );

        let finish = login_request(
            7,
            ISID,
            0,
            0,
            1,
            2,
            0,
            0,
            STAGE_OPERATIONAL,
            STAGE_FULL_FEATURE,
            true,
            false,
            b"",
        );
        let third = state.handle(&finish);
        assert!(third.complete);
        assert_eq!(third.pdu.bhs[1], FLAG_TRANSIT | (1 << 2) | 3);
        assert_eq!(get_u16(&third.pdu.bhs, 14), SESSION_TSIH);
        assert_eq!(third.pdu.data.len(), 0);
    }

    #[test]
    fn continuation_pdus_accumulate_text() {
        let mut state = LoginState::new(TARGET);
        let part1 = format!("InitiatorName=iqn.test:init\0TargetName={TARGET}\0");
        let first = state.handle(&request(
            3,
            STAGE_OPERATIONAL,
            STAGE_OPERATIONAL,
            false,
            true,
            &part1,
        ));
        assert!(!first.close);
        assert!(!first.complete);
        assert!(first.pdu.data.is_empty());
        assert_eq!(first.pdu.bhs[1], (1 << 2));
        assert_eq!(get_u16(&first.pdu.bhs, 14), 0);

        let part2 = "SessionType=Normal\0HeaderDigest=None\0";
        let final_req = login_request(
            3,
            ISID,
            0,
            0,
            1,
            1,
            0,
            0,
            STAGE_OPERATIONAL,
            STAGE_FULL_FEATURE,
            true,
            false,
            part2.as_bytes(),
        );
        let second = state.handle(&final_req);
        assert!(second.complete);
        assert_eq!(
            reply_value(&second.pdu, "HeaderDigest").as_deref(),
            Some("None")
        );
        assert_eq!(
            reply_value(&second.pdu, "MaxRecvDataSegmentLength").as_deref(),
            Some("65536")
        );
    }

    #[test]
    fn missing_and_mismatched_names() {
        let mut state = LoginState::new(TARGET);
        let missing_initiator = format!("TargetName={TARGET}\0");
        let reply = state.handle(&request(1, 1, 1, false, false, &missing_initiator));
        assert_login_error(&reply, 0x07);

        let mut state = LoginState::new(TARGET);
        let reply = state.handle(&request(
            1,
            1,
            1,
            false,
            false,
            "InitiatorName=iqn.test:i\0",
        ));
        assert_login_error(&reply, 0x07);

        let mut state = LoginState::new(TARGET);
        let wrong_target = "InitiatorName=iqn.test:i\0TargetName=iqn.other:disk\0";
        let reply = state.handle(&request(1, 1, 1, false, false, wrong_target));
        assert_login_error(&reply, 0x03);

        let mut state = LoginState::new(TARGET);
        let bad_type =
            format!("InitiatorName=iqn.test:i\0TargetName={TARGET}\0SessionType=Bogus\0");
        let reply = state.handle(&request(1, 1, 1, false, false, &bad_type));
        assert_login_error(&reply, 0x09);
    }

    #[test]
    fn discovery_session_target_name_optional() {
        let mut state = LoginState::new(TARGET);
        let text = "InitiatorName=iqn.test:i\0SessionType=Discovery\0";
        let reply = state.handle(&request(
            1,
            STAGE_OPERATIONAL,
            STAGE_FULL_FEATURE,
            true,
            false,
            text,
        ));
        assert!(reply.complete);
        let params = reply.params.unwrap();
        assert_eq!(params.session_type, SessionType::Discovery);
        assert_eq!(params.max_connections, 1);

        let mut state = LoginState::new(TARGET);
        let text = "InitiatorName=iqn.test:i\0SessionType=Discovery\0TargetName=iqn.other:x\0";
        let reply = state.handle(&request(
            1,
            STAGE_OPERATIONAL,
            STAGE_FULL_FEATURE,
            true,
            false,
            text,
        ));
        assert_login_error(&reply, 0x03);
    }

    #[test]
    fn header_validation_errors() {
        let mut state = LoginState::new(TARGET);
        let mut pdu = request(1, 0, 1, true, false, "");
        pdu.bhs[3] = 1; // version-min > 0
        assert_login_error(&state.handle(&pdu), 0x05);

        let mut state = LoginState::new(TARGET);
        let mut pdu = request(1, 0, 1, true, false, "");
        pdu.bhs[2] = 0;
        pdu.bhs[3] = 1;
        assert_login_error(&state.handle(&pdu), 0x05);

        let mut state = LoginState::new(TARGET);
        let mut pdu = request(1, 0, 1, true, false, "");
        pdu.bhs[15] = 5; // TSIH nonzero
        assert_login_error(&state.handle(&pdu), 0x0a);

        let mut state = LoginState::new(TARGET);
        let pdu = request(1, 0, 1, true, true, "A=B\0");
        assert_login_error(&state.handle(&pdu), 0x0b);

        let mut state = LoginState::new(TARGET);
        let text = format!("InitiatorName=iqn.test:i\0TargetName={TARGET}\0");
        let first = state.handle(&request(1, 0, 0, false, false, &text));
        assert!(!first.close);
        let mut second = request(2, 0, 1, true, false, "");
        second.bhs[12] ^= 0xFF; // ISID changed
        assert_login_error(&state.handle(&second), 0x0b);

        let mut state = LoginState::new(TARGET);
        let text = format!("InitiatorName=iqn.test:i\0TargetName={TARGET}\0");
        let first = state.handle(&request(1, 0, 0, false, false, &text));
        assert!(!first.close);
        let second = request(2, 0, 1, true, false, "");
        assert_login_error(&state.handle(&second), 0x0b);

        let mut state = LoginState::new(TARGET);
        let mut pdu = request(1, 1, 3, true, false, "InitiatorName=iqn.test:i\0");
        pdu.bhs[1] = FLAG_TRANSIT | (3 << 2) | 3; // CSG=3 invalid
        assert_login_error(&state.handle(&pdu), 0x0b);
    }

    #[test]
    fn auth_and_digest_negotiation() {
        let mut state = LoginState::new(TARGET);
        let text = format!("InitiatorName=iqn.test:i\0TargetName={TARGET}\0AuthMethod=CHAP\0");
        let reply = state.handle(&request(1, 1, 1, false, false, &text));
        assert_login_error(&reply, 0x01);

        let mut state = LoginState::new(TARGET);
        let text = format!(
            "InitiatorName=iqn.test:i\0TargetName={TARGET}\0AuthMethod=None\0\
             HeaderDigest=Bogus,None\0DataDigest=Bogus\0"
        );
        let reply = state.handle(&request(1, 1, 1, false, false, &text));
        assert!(!reply.close);
        assert_eq!(
            reply_value(&reply.pdu, "AuthMethod").as_deref(),
            Some("None")
        );
        assert_eq!(
            reply_value(&reply.pdu, "HeaderDigest").as_deref(),
            Some("None")
        );
        assert_eq!(
            reply_value(&reply.pdu, "DataDigest").as_deref(),
            Some("Reject")
        );
        assert_eq!(
            reply_value(&reply.pdu, "MaxRecvDataSegmentLength").as_deref(),
            Some("65536")
        );
    }

    #[test]
    fn key_negotiation_table() {
        let mut state = LoginState::new(TARGET);
        let text = format!(
            "InitiatorName=iqn.test:i\0TargetName={TARGET}\0\
             InitialR2T=No\0ImmediateData=No\0MaxBurstLength=100000\0FirstBurstLength=200000\0\
             MaxOutstandingR2T=8\0DefaultTime2Wait=0\0DefaultTime2Retain=60\0\
             ErrorRecoveryLevel=2\0MaxConnections=4\0DataPDUInOrder=No\0DataSequenceInOrder=No\0"
        );
        let reply = state.handle(&request(
            1,
            STAGE_OPERATIONAL,
            STAGE_OPERATIONAL,
            false,
            false,
            &text,
        ));
        assert!(!reply.close);
        let pdu = &reply.pdu;
        assert_eq!(reply_value(pdu, "InitialR2T").as_deref(), Some("Yes"));
        assert_eq!(reply_value(pdu, "ImmediateData").as_deref(), Some("No"));
        assert_eq!(
            reply_value(pdu, "MaxBurstLength").as_deref(),
            Some("100000")
        );
        assert_eq!(
            reply_value(pdu, "FirstBurstLength").as_deref(),
            Some("65536")
        );
        assert_eq!(reply_value(pdu, "MaxOutstandingR2T").as_deref(), Some("1"));
        assert_eq!(reply_value(pdu, "DefaultTime2Wait").as_deref(), Some("2"));
        assert_eq!(
            reply_value(pdu, "DefaultTime2Retain").as_deref(),
            Some("20")
        );
        assert_eq!(reply_value(pdu, "ErrorRecoveryLevel").as_deref(), Some("0"));
        assert_eq!(reply_value(pdu, "MaxConnections").as_deref(), Some("1"));
        assert_eq!(reply_value(pdu, "DataPDUInOrder").as_deref(), Some("Yes"));
        assert_eq!(
            reply_value(pdu, "DataSequenceInOrder").as_deref(),
            Some("Yes")
        );
        let params = state.params();
        assert_eq!(params.max_burst_length, 100_000);
        assert_eq!(params.first_burst_length, 65_536);
        assert!(!params.immediate_data);
        assert_eq!(params.default_time2wait, 2);
        assert_eq!(params.default_time2retain, 20);
    }

    #[test]
    fn first_burst_clamped_to_negotiated_max_burst() {
        let mut state = LoginState::new(TARGET);
        let text = format!(
            "InitiatorName=iqn.test:i\0TargetName={TARGET}\0\
             MaxBurstLength=4096\0FirstBurstLength=8192\0"
        );
        let reply = state.handle(&request(
            1,
            STAGE_OPERATIONAL,
            STAGE_OPERATIONAL,
            false,
            false,
            &text,
        ));
        assert_eq!(
            reply_value(&reply.pdu, "MaxBurstLength").as_deref(),
            Some("4096")
        );
        assert_eq!(
            reply_value(&reply.pdu, "FirstBurstLength").as_deref(),
            Some("4096")
        );
        assert_eq!(state.params().first_burst_length, 4096);
    }

    #[test]
    fn invalid_values_are_rejected_per_key() {
        let mut state = LoginState::new(TARGET);
        let text = format!(
            "InitiatorName=iqn.test:i\0TargetName={TARGET}\0\
             InitialR2T=Maybe\0ImmediateData=2\0MaxBurstLength=511\0FirstBurstLength=16777216\0\
             MaxOutstandingR2T=0\0DefaultTime2Wait=3601\0DefaultTime2Retain=abc\0\
             ErrorRecoveryLevel=3\0MaxConnections=0\0TaskReporting=FastAbort\0\
             iSCSIProtocolLevel=2\0IFMarker=Yes\0OFMarker=Yes\0IFMarkInt=Iron\0\
             CHAP_A=5\0X-Vendor-Key=1\0UnknownKey=1\0"
        );
        let reply = state.handle(&request(
            1,
            STAGE_OPERATIONAL,
            STAGE_OPERATIONAL,
            false,
            false,
            &text,
        ));
        assert!(!reply.close);
        let pdu = &reply.pdu;
        for key in [
            "InitialR2T",
            "ImmediateData",
            "MaxBurstLength",
            "FirstBurstLength",
            "MaxOutstandingR2T",
            "DefaultTime2Wait",
            "DefaultTime2Retain",
            "ErrorRecoveryLevel",
            "MaxConnections",
            "TaskReporting",
            "iSCSIProtocolLevel",
            "IFMarker",
            "OFMarker",
            "IFMarkInt",
        ] {
            assert_eq!(reply_value(pdu, key).as_deref(), Some("Reject"), "{key}");
        }
        assert_eq!(reply_value(pdu, "CHAP_A").as_deref(), Some("Irrelevant"));
        assert_eq!(
            reply_value(pdu, "X-Vendor-Key").as_deref(),
            Some("NotUnderstood")
        );
        assert_eq!(
            reply_value(pdu, "UnknownKey").as_deref(),
            Some("NotUnderstood")
        );
    }

    #[test]
    fn reserved_proposals_are_protocol_errors() {
        let mut state = LoginState::new(TARGET);
        let text = format!("InitiatorName=iqn.test:i\0TargetName={TARGET}\0HeaderDigest=Reject\0");
        let reply = state.handle(&request(1, 1, 1, false, false, &text));
        assert_login_error(&reply, 0x00);
    }

    #[test]
    fn limits_on_requests_and_text_size() {
        let mut state = LoginState::new(TARGET);
        let text = format!("InitiatorName=iqn.test:i\0TargetName={TARGET}\0");
        let first = state.handle(&request(1, 1, 1, false, false, &text));
        assert!(!first.close);
        let request_no = request(1, 1, 1, false, false, "");
        let mut last = first;
        for _ in 0..31 {
            last = state.handle(&request_no);
        }
        assert!(!last.close);
        let overflow = state.handle(&request_no);
        assert_login_error(&overflow, 0x0b);

        let mut state = LoginState::new(TARGET);
        let big = vec![b'A'; 65537];
        let mut pdu = request(1, 1, 1, false, true, "");
        pdu.data = big;
        let reply = state.handle(&pdu);
        assert_login_error(&reply, 0x0b);
    }

    #[test]
    fn tpg_tag_and_mrdsl_declared_once() {
        let mut state = LoginState::new(TARGET);
        let security = format!("InitiatorName=iqn.test:i\0TargetName={TARGET}\0");
        let r1 = state.handle(&request(1, 0, 0, false, false, &security));
        assert_eq!(
            reply_value(&r1.pdu, "TargetPortalGroupTag").as_deref(),
            Some("1")
        );
        assert_eq!(reply_value(&r1.pdu, "MaxRecvDataSegmentLength"), None);
        let r2 = state.handle(&request(1, 0, 0, false, false, "HeaderDigest=None\0"));
        assert_eq!(reply_value(&r2.pdu, "TargetPortalGroupTag"), None);
        assert_eq!(
            reply_value(&r2.pdu, "HeaderDigest").as_deref(),
            Some("None")
        );
        let r3 = state.handle(&request(1, 0, 1, true, false, ""));
        assert_eq!(reply_value(&r3.pdu, "MaxRecvDataSegmentLength"), None);
        let r4 = state.handle(&request(1, 1, 3, true, false, ""));
        assert!(r4.complete);
        assert_eq!(reply_value(&r4.pdu, "TargetPortalGroupTag"), None);
        assert_eq!(
            reply_value(&r4.pdu, "MaxRecvDataSegmentLength").as_deref(),
            Some("65536")
        );
    }

    #[test]
    fn initiator_mrdsl_is_declared_without_reply() {
        let mut state = LoginState::new(TARGET);
        let text = format!(
            "InitiatorName=iqn.test:i\0TargetName={TARGET}\0MaxRecvDataSegmentLength=16384\0\
             X#NodeArchitecture=TestInitiator\0"
        );
        let reply = state.handle(&request(1, 1, 3, true, false, &text));
        assert!(reply.complete);
        assert_eq!(
            reply_value(&reply.pdu, "MaxRecvDataSegmentLength").as_deref(),
            Some("65536")
        );
        let params = reply.params.unwrap();
        assert_eq!(params.initiator_mrdsl, 16384);
        // The reply declares the target MRDSL only once; initiator's declaration is not echoed.
        let pairs = reply_text(&reply.pdu);
        assert_eq!(
            pairs
                .iter()
                .filter(|pair| pair.key.eq_ignore_ascii_case("MaxRecvDataSegmentLength"))
                .count(),
            1
        );
        assert_eq!(find_last(&pairs, "X#NodeArchitecture"), None);

        let mut state = LoginState::new(TARGET);
        let text = format!(
            "InitiatorName=iqn.test:i\0TargetName={TARGET}\0MaxRecvDataSegmentLength=100\0"
        );
        let reply = state.handle(&request(1, 1, 3, true, false, &text));
        assert_eq!(reply.params.unwrap().initiator_mrdsl, 8192);
    }

    #[test]
    fn continuation_flag_with_transit_is_invalid() {
        let mut state = LoginState::new(TARGET);
        let mut pdu = request(1, 0, 1, true, false, "");
        pdu.bhs[1] |= FLAG_CONTINUE;
        assert_eq!(state.handle(&pdu).pdu.bhs[37], 0x0b);
        assert_eq!(FLAG_CONTINUE, 0x40);
    }
}
