use super::provider::LlmCallConfig;

/// Execution-time inference parameters for LLM calls.
///
/// These values should be sourced from `ResolvedLlmConfig` (TOML + env + CLI)
/// rather than hardcoded defaults.
#[derive(Debug, Clone)]
pub struct InferenceConfig {
    pub temperature: f64,
    pub seed: Option<u64>,
    pub max_tokens: usize,
    /// `None` = thinking disabled (provider default for DeepSeek V4.x).
    pub thinking: Option<bool>,
}

impl InferenceConfig {
    pub fn to_call_config(&self) -> LlmCallConfig {
        LlmCallConfig {
            temperature: self.temperature,
            max_tokens: self.max_tokens,
            thinking: self.thinking,
            seed: self.seed,
        }
    }
}
