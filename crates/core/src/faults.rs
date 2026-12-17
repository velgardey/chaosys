//! Single source for discovery, validation, plan defaults and the agent's
//! allowlist. A new effect must have explicit execution semantics in the agent.
use serde::Serialize;

#[derive(Copy, Clone, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Effect {
    Respond(u16),
    DelayMs(u64),
    MalformedJson,
    EmptyBody,
    MissingFields,
}

#[derive(Serialize)]
pub struct Fault {
    pub id: &'static str,
    pub description: &'static str,
    pub effect: Effect,
    #[serde(skip)]
    pub(crate) default: bool,
}

impl Fault {
    pub fn simulator_status(&self) -> u16 {
        match self.effect {
            Effect::Respond(code) => code,
            Effect::DelayMs(_)
            | Effect::MalformedJson
            | Effect::EmptyBody
            | Effect::MissingFields => 200,
        }
    }
}

pub const CATALOG: &[Fault] = &[
    Fault {
        id: "http-429",
        description: "Rate limit  ·  check retry behavior",
        default: true,
        effect: Effect::Respond(429),
    },
    Fault {
        id: "http-500",
        description: "Internal error  ·  check error handling",
        default: true,
        effect: Effect::Respond(500),
    },
    Fault {
        id: "http-503",
        description: "Unavailable  ·  check fallback behavior",
        default: true,
        effect: Effect::Respond(503),
    },
    Fault {
        id: "delay",
        description: "750 ms latency  ·  check deadlines",
        default: true,
        effect: Effect::DelayMs(750),
    },
    Fault {
        id: "http-502",
        description: "Bad gateway  ·  check upstream error handling",
        default: false,
        effect: Effect::Respond(502),
    },
    Fault {
        id: "http-504",
        description: "Gateway timeout  ·  check timeout handling",
        default: false,
        effect: Effect::Respond(504),
    },
    Fault {
        id: "malformed-json",
        description: "Invalid JSON with HTTP 200  ·  check parsing errors",
        default: false,
        effect: Effect::MalformedJson,
    },
    Fault {
        id: "empty-body",
        description: "Empty body with HTTP 200  ·  check missing data",
        default: false,
        effect: Effect::EmptyBody,
    },
    Fault {
        id: "http-404",
        description: "Not found  ·  check missing resource handling",
        default: false,
        effect: Effect::Respond(404),
    },
    Fault {
        id: "http-408",
        description: "Request timeout  ·  check retry behavior",
        default: false,
        effect: Effect::Respond(408),
    },
    Fault {
        id: "http-409",
        description: "Conflict  ·  check stale state handling",
        default: false,
        effect: Effect::Respond(409),
    },
    Fault {
        id: "missing-fields",
        description: "Empty JSON object with HTTP 200  ·  check required fields",
        default: false,
        effect: Effect::MissingFields,
    },
];

pub fn find(id: &str) -> Option<&'static Fault> {
    CATALOG.iter().find(|f| f.id == id)
}
