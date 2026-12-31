// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The envelope of a MOS (Media Object Server protocol) message, its kinds and its times.
//!
//! Every message is `<mos>` with `<mosID>`, `<ncsID>` (the NCS: Newsroom Computer System), `<messageID>` and one
//! body element. Here a message is that envelope and its body as an XML (Extensible Markup Language) element
//! (xml.rs), so that every field the specification has, and every one it does not, goes through unchanged.
//!
//! The kinds (MOS 2.8.5 and 4.0, profiles 0 … 7), each with the port it travels on:
//! - lower (10540, media object metadata): mosAck, mosObj, mosReqObj, mosReqAll, mosListAll, mosObjCreate,
//!   mosReqObjAction, heartbeat, reqMachInfo, listMachInfo.
//! - upper (10541, running order): roAck and every `ro*` message, mosItemReplace, roReqStoryAction.
//! - query (10542): mosReqSearchableSchema, mosListSearchableSchema, mosReqObjList, mosObjList.
//!
//! Profile 0's heartbeat, reqMachInfo and listMachInfo go on whichever port is in use.

use crate::xml::Element;

/// A port of MOS. Why: each message goes on its own port, and each port waits for one answer at a time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Port {
    /// 10540: media object metadata.
    Lower,
    /// 10541: running orders.
    Upper,
    /// 10542: object searches (profile 3).
    Query,
}

impl Port {
    pub const ALL: [Port; 3] = [Port::Lower, Port::Upper, Port::Query];

    /// The specification's default number.
    pub fn default_number(self) -> u16 {
        match self {
            Port::Lower => 10540,
            Port::Upper => 10541,
            Port::Query => 10542,
        }
    }

    /// The name used in the API (Application Programming Interface), the settings and the face.
    pub fn name(self) -> &'static str {
        match self {
            Port::Lower => "lower",
            Port::Upper => "upper",
            Port::Query => "query",
        }
    }

    /// The MOS 4.0 WebSocket channel of this port ("mom", "ro", "aux").
    pub fn channel(self) -> &'static str {
        match self {
            Port::Lower => "mom",
            Port::Upper => "ro",
            Port::Query => "aux",
        }
    }

    pub fn from_name(name: &str) -> Option<Port> {
        match name {
            "lower" | "mom" | "10540" => Some(Port::Lower),
            "upper" | "ro" | "10541" => Some(Port::Upper),
            "query" | "aux" | "10542" => Some(Port::Query),
            _ => None,
        }
    }
}

/// Gives the port a message of this kind travels on.
pub fn port_of(kind: &str) -> Port {
    match kind {
        "mosReqSearchableSchema" | "mosListSearchableSchema" | "mosReqObjList" | "mosObjList" => {
            Port::Query
        }
        "mosItemReplace" | "roReqStoryAction" => Port::Upper,
        _ if kind.starts_with("ro") => Port::Upper,
        _ => Port::Lower,
    }
}

/// True for the kinds that answer another message (a sender waits for one of these, and they are never answered).
pub fn is_answer(kind: &str) -> bool {
    matches!(
        kind,
        "mosAck"
            | "roAck"
            | "listMachInfo"
            | "mosListAll"
            | "mosObjList"
            | "mosListSearchableSchema"
            | "roList"
            | "roListAll"
            | "ncsAck"
    )
}

/// One message: the envelope's identifiers and its body.
#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    pub mos_id: String,
    pub newsroom_id: String,
    /// The message identifier; None for keepAlive and for answers that leave it out.
    pub message_id: Option<i64>,
    /// The body: heartbeat, roCreate, mosObj …
    pub body: Element,
}

impl Message {
    pub fn new(mos_id: &str, newsroom_id: &str, message_id: Option<i64>, body: Element) -> Self {
        Message {
            mos_id: mos_id.to_string(),
            newsroom_id: newsroom_id.to_string(),
            message_id,
            body,
        }
    }

    /// The kind: the name of the body.
    pub fn kind(&self) -> &str {
        &self.body.name
    }

    /// Reads a message from its XML text. The body is the first element that is not an identifier.
    pub fn parse(text: &str) -> Result<Message, String> {
        let root = crate::xml::parse(text)?;
        if root.name != "mos" {
            return Err(format!("the root is <{}>, not <mos>", root.name));
        }
        let body = root
            .elements()
            .find(|element| !matches!(element.name.as_str(), "mosID" | "ncsID" | "messageID"))
            .cloned()
            .ok_or("a <mos> with no message in it")?;
        let message_id = root
            .optional_text("messageID")
            .map(|text| {
                text.parse::<i64>()
                    .map_err(|_| format!("messageID {text}: not a whole number"))
            })
            .transpose()?;
        Ok(Message {
            mos_id: root.text_of("mosID"),
            newsroom_id: root.text_of("ncsID"),
            message_id,
            body,
        })
    }

    /// Writes the message as XML text: the envelope in the specification's order, then the body.
    pub fn to_xml(&self) -> String {
        let mut root = Element::new("mos")
            .with_text("mosID", &self.mos_id)
            .with_text("ncsID", &self.newsroom_id);
        if let Some(message_id) = self.message_id {
            root = root.with_text("messageID", &message_id.to_string());
        }
        root.with(self.body.clone()).to_xml()
    }
}

/// Gives now in the specification's time format, in universal time: year-month-dayThours:minutes:seconds,dddZ.
pub fn now_text() -> String {
    time_text(wbs_common::now_seconds())
}

/// Gives a moment (seconds since 1970, universal time) in the specification's format.
pub fn time_text(seconds_since_1970: f64) -> String {
    let whole = seconds_since_1970.floor() as i64;
    let thousandths = ((seconds_since_1970 - whole as f64) * 1000.0).floor() as i64;
    let (days, second_of_day) = (whole.div_euclid(86_400), whole.rem_euclid(86_400));
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02},{thousandths:03}Z",
        second_of_day / 3600,
        second_of_day / 60 % 60,
        second_of_day % 60
    )
}

/// Reads a time in the specification's format (year-month-day'T'hours:minutes:seconds[,ddd][Z | ±hours:minutes], a "." for the "," too) into
/// seconds since 1970, universal time. A time with no zone is taken as universal time.
pub fn parse_time(text: &str) -> Option<f64> {
    let text = text.trim();
    let (date, time) = text.split_once('T')?;
    let mut date_parts = date.split('-').map(|part| part.parse::<i64>());
    let (year, month, day) = (
        date_parts.next()?.ok()?,
        date_parts.next()?.ok()?,
        date_parts.next()?.ok()?,
    );
    let zone_at = time
        .find(['Z', '+'])
        .or_else(|| time.rfind('-'))
        .unwrap_or(time.len());
    let (clock, zone) = time.split_at(zone_at);
    let mut clock_parts = clock.split(':');
    let hours: i64 = clock_parts.next()?.parse().ok()?;
    let minutes: i64 = clock_parts.next()?.parse().ok()?;
    let seconds: f64 = clock_parts
        .next()
        .unwrap_or("0")
        .replace(',', ".")
        .parse()
        .ok()?;
    let offset_seconds = match zone {
        "" | "Z" => 0,
        _ => {
            let sign = if zone.starts_with('-') { -1 } else { 1 };
            let (offset_hours, offset_minutes) =
                zone[1..].split_once(':').unwrap_or((&zone[1..], "0"));
            sign * (offset_hours.parse::<i64>().ok()? * 3600
                + offset_minutes.parse::<i64>().ok()? * 60)
        }
    };
    Some(
        (days_from_civil(year, month, day) * 86_400 + hours * 3600 + minutes * 60 - offset_seconds)
            as f64
            + seconds,
    )
}

/// The civil date of a day count since 1970-01-01 (Howard Hinnant's algorithm).
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    (year_of_era + era * 400 + i64::from(month <= 2), month, day)
}

/// The day count since 1970-01-01 of a civil date.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year.rem_euclid(400);
    let month_index = if month > 2 { month - 3 } else { month + 9 };
    let day_of_year = (153 * month_index + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// Gives a duration in seconds from a MOS duration: objDur samples at objTB samples a second.
pub fn duration_seconds(samples: &str, time_base: &str) -> Option<f64> {
    let samples: f64 = samples.trim().parse().ok()?;
    let time_base: f64 = time_base
        .trim()
        .parse()
        .ok()
        .filter(|rate: &f64| *rate > 0.0)?;
    Some(samples / time_base)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_and_writes_the_specification_example() {
        let text = "<mos>\n<mosID>aircache.newscenter.com</mosID>\n<ncsID>ncs.newscenter.com</ncsID>\n<messageID>99</messageID>\n<mosAck>\n<objID>M000123</objID>\n<objRev>1</objRev>\n<status>ACK</status>\n<statusDescription></statusDescription>\n</mosAck>\n</mos>";
        let message = Message::parse(text).unwrap();
        assert_eq!(
            (
                message.mos_id.as_str(),
                message.newsroom_id.as_str(),
                message.message_id,
                message.kind()
            ),
            (
                "aircache.newscenter.com",
                "ncs.newscenter.com",
                Some(99),
                "mosAck"
            )
        );
        assert_eq!(message.body.text_of("status"), "ACK");
        assert_eq!(Message::parse(&message.to_xml()).unwrap(), message);
        assert!(Message::parse("<notmos><heartbeat/></notmos>").is_err());
        assert!(Message::parse("<mos><mosID>a</mosID></mos>").is_err());
    }

    #[test]
    fn times_round_trip_and_read_the_specification_forms() {
        assert_eq!(time_text(0.0), "1970-01-01T00:00:00,000Z");
        assert_eq!(time_text(1_239_459_727.125), "2009-04-11T14:22:07,125Z");
        assert_eq!(
            parse_time("2009-04-11T14:22:07,125Z"),
            Some(1_239_459_727.125)
        );
        assert_eq!(
            parse_time("2009-04-11T09:22:07,125-05:00"),
            Some(1_239_459_727.125)
        );
        assert_eq!(parse_time("2009-04-11T14:22:07"), Some(1_239_459_727.0));
        assert_eq!(parse_time("not a time"), None);
        assert_eq!(
            duration_seconds("1800", "59.94").map(|seconds| (seconds * 100.0).round()),
            Some(3003.0)
        );
    }

    #[test]
    fn knows_the_port_of_each_kind() {
        assert_eq!(
            (
                port_of("roCreate"),
                port_of("mosObj"),
                port_of("mosReqObjList"),
                port_of("mosItemReplace"),
                port_of("heartbeat")
            ),
            (
                Port::Upper,
                Port::Lower,
                Port::Query,
                Port::Upper,
                Port::Lower
            )
        );
    }
}
