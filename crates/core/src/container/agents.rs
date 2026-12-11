//! AI agent templates (Hermes Agent, OpenClaw, n8n). Filled in sub-phase C.

use super::AgentTemplate;
use crate::validate::ValidationError;

/// Only setting names the template allows, with plain one-line values.
pub fn check_settings(_t: AgentTemplate, settings: &[(String, String)]) -> Result<(), ValidationError> {
    if !settings.is_empty() {
        return Err(ValidationError::Other("this template has no settings".into()));
    }
    Ok(())
}
