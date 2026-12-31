// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! MOS (Media Object Server protocol) plugs in /api/mos (the face's), /api/mos/monitor (every message in and out)
//! and /api/mos/timeline (the marks of the loudness timeline) and /api/mos/assets (the recordings of the Tap in the rundowns), and starts its listeners on :10540 … :10543.

use wbs_plugin::reply::loads_object;
use wbs_plugin::{json_reply, Plugin, RouteResult};

struct Mos;

impl Plugin for Mos {
    wbs_plugin::endpoints!();
    fn name(&self) -> &'static str {
        "mos"
    }
    fn devices(&self) -> Vec<wbs_plugin::Device> {
        crate::devices()
    }
    fn start(&self) {
        crate::start();
    }
    fn get(&self, path: &str, query: &str) -> Option<RouteResult> {
        match path {
            "/api/mos" => Some(Ok(json_reply(&crate::status(query)))),
            "/api/mos/monitor" => Some(Ok(json_reply(&crate::monitor(query)))),
            "/api/mos/assets" => Some(Ok(json_reply(&crate::assets::status()))),
            "/api/mos/timeline" => Some(Ok(json_reply(&crate::timeline(query)))),
            _ => None,
        }
    }
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        match path {
            "/api/mos" => Some(
                loads_object(body)
                    .and_then(|request| crate::post(&request))
                    .map(|answer| json_reply(&answer)),
            ),
            "/api/mos/assets" => Some(Ok(crate::assets::post(body))),
            "/api/mos/monitor" => Some(
                loads_object(body)
                    .and_then(|request| crate::post_monitor(&request))
                    .map(|answer| json_reply(&answer)),
            ),
            _ => None,
        }
    }
}

/// Plug MOS into the host.
pub fn plug() {
    wbs_plugin::register(&Mos);
}
