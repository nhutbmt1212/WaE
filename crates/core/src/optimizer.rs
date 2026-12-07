use crate::config::{GameProfile, Settings};
use anyhow::Result;
use serde_json::Value;

pub struct ApplyCtx<'a> {
    pub game_pids: Vec<u32>,
    pub background_pids: Vec<u32>,
    pub profile: &'a GameProfile,
    pub settings: &'a Settings,
}

pub trait Optimizer {
    fn id(&self) -> &'static str;
    fn is_supported(&self) -> bool {
        true
    }
    fn apply(&self, ctx: &ApplyCtx) -> Result<Value>;
    fn revert(&self, undo: &Value) -> Result<()>;
}
