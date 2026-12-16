//! Single source for discovery, validation, plan defaults and the agent's
//! allowlist. A new effect must have explicit execution semantics in the agent.
use serde::Serialize;

#[derive(Copy, Clone, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Effect {
    Respond(u16),
    DelayMs(u64),
}

#[derive(Serialize)]
pub struct Fault {
    pub id: &'static str,
    pub description: &'static str,
    pub effect: Effect,
}

impl Fault {
    pub fn simulator_status(&self) -> u16 {
        match self.effect {
            Effect::Respond(code) => code,
            Effect::DelayMs(_) => 200,
        }
    }
}

pub const CATALOG: &[Fault] = &[
    Fault {
        id: "http-429",
        description: "Rate limit  ·  check retry behavior",
        effect: Effect::Respond(429),
    },
    Fault {
        id: "http-500",
        description: "Internal error  ·  check error handling",
        effect: Effect::Respond(500),
    },
    Fault {
        id: "http-503",
        description: "Unavailable  ·  check fallback behavior",
        effect: Effect::Respond(503),
    },
    Fault {
        id: "delay",
        description: "750 ms latency  ·  check deadlines",
        effect: Effect::DelayMs(750),
    },
];

pub fn find(id: &str) -> Option<&'static Fault> {
    CATALOG.iter().find(|f| f.id == id)
}
