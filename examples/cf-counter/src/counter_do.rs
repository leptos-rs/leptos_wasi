//! The counter's authoritative store: one Durable Object, one name.
//!
//! A Durable Object instance is single-threaded and its storage operations
//! within one event are transactional, so the read-modify-write below cannot
//! interleave with another increment. This is the strongly consistent
//! replacement for the KV version, whose separate read and write lost
//! increments to cross-region cache staleness.

use worker::{
    DurableObject, Env, Request, Response, Result, State, durable_object,
};

#[durable_object]
pub struct Counter {
    state: State,
}

impl DurableObject for Counter {
    fn new(state: State, _env: Env) -> Self {
        Self { state }
    }

    async fn fetch(&self, req: Request) -> Result<Response> {
        let storage = self.state.storage();
        let current: i32 = storage.get("count").await?.unwrap_or(0);
        if req.path() == "/increment" {
            let next = current + 1;
            storage.put("count", next).await?;
            Response::ok(next.to_string())
        } else {
            Response::ok(current.to_string())
        }
    }
}
