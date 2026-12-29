//! 移动端无拼音上下文联想预测接口。
//!
//! 复用 [`Engine::associate`]（用户个人高频搭配 `UserPairs` + `words.lm` + 可选 `nnlm.bin`），
//! 为 Android / iOS / HarmonyOS NEXT 提供统一的联想参数校验与输出转换。

use crate::Engine;

/// 联想预测默认返回条数。
pub const DEFAULT_PREDICT_LIMIT: usize = 8;

/// 联想预测最大返回条数。
pub const MAX_PREDICT_LIMIT: usize = 20;

/// 无拼音联想预测参数。
#[derive(Clone, Copy, Debug)]
pub struct PredictOptions {
    /// 期望返回的最大联想词数（自动钳制到 `1..=MAX_PREDICT_LIMIT`）。
    pub limit: usize,
    /// 是否按当前简繁设置转换为显示文本。
    pub shown_text: bool,
}

impl Default for PredictOptions {
    fn default() -> Self {
        Self {
            limit: DEFAULT_PREDICT_LIMIT,
            shown_text: true,
        }
    }
}

/// 根据光标前上文 `prev_text` 预测后续常用词。
///
/// 当上文为空、仅包含空白或 `limit == 0` 时直接返回空列表。
pub fn predict_next_words(engine: &Engine, prev_text: &str, opts: PredictOptions) -> Vec<String> {
    if prev_text.trim().is_empty() || opts.limit == 0 {
        return Vec::new();
    }
    let limit = opts.limit.clamp(1, MAX_PREDICT_LIMIT);
    let words = engine.associate(prev_text, "", limit);
    if opts.shown_text {
        words.into_iter().map(|w| engine.shown_text(&w)).collect()
    } else {
        words
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::lexicon::MemoryLexicon;
    use crate::lm::BigramLm;

    #[test]
    fn predict_returns_empty_on_blank_or_zero_limit() {
        let engine = Engine::new(Arc::new(MemoryLexicon::new()), Arc::new(BigramLm::new()));
        assert!(predict_next_words(&engine, "", PredictOptions::default()).is_empty());
        assert!(predict_next_words(&engine, "   ", PredictOptions::default()).is_empty());
        assert!(predict_next_words(
            &engine,
            "你好",
            PredictOptions {
                limit: 0,
                shown_text: true
            }
        )
        .is_empty());
    }

    #[test]
    fn predict_options_default_is_bounded() {
        let opts = PredictOptions::default();
        assert!(opts.limit >= 1 && opts.limit <= MAX_PREDICT_LIMIT);
        assert!(opts.shown_text);
    }
}
