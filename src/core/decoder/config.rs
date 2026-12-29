use std::path::PathBuf;

/// 打分的额外先验。词/字的基础分使用归一化后的 log 概率：
/// 词：ln(weight / 词频总和)，字：ln(字频 / 字频总和)。
#[derive(Debug, Clone, Copy)]
pub struct ScoringWeights {
    /// p = 0,1,2 个形码去重键的先验。
    pub marker_len: [f64; 3],
    /// 去重标记不在最后一个字时的额外惩罚。
    pub marker_not_last: f64,
    /// 每增加一个词边界（分词）的得分惩罚；用于抑制 2+2 等组合候选过量。
    pub segmentation_penalty: f64,
}

impl Default for ScoringWeights {
    fn default() -> Self {
        Self {
            marker_len: [0.0, 0.0, -0.3],
            marker_not_last: -0.5,
            segmentation_penalty: -0.8,
        }
    }
}

#[derive(Debug, Clone)]
pub struct DecoderConfig {
    pub max_chars: usize,
    pub max_input_len: usize,
    pub max_candidates: usize,
    pub k_per_state: usize,
    pub max_words_per_base: usize,
    /// 多词组合（如 2+2）在完整候选中最多保留多少个；单字/单词候选不受此限制。
    pub max_multiword_candidates: usize,
    /// 部分选择中首词候选的数量上限；首字候选不限制，放在最后兜底。
    pub max_partial_words: usize,
    /// 部分选择候选的输入覆盖精确分权重；只影响部分选择排序。
    pub partial_precision_weight: f64,
    /// 是否启用本地个性化上下文语言模型。
    pub personal_lm_enabled: bool,
    /// 上下文残差分的权重；只做小幅修正。
    pub personal_lm_weight: f64,
    /// 上下文保留多少个词。
    pub personal_lm_context_len: usize,
    /// 个人上下文统计的半衰期（天）。
    pub personal_lm_half_life_days: f64,
    /// 一个 bigram 至少出现多少次才参与残差分。
    pub personal_lm_min_pair_count: f64,
    /// 单个候选上下文残差分的上限。
    pub personal_lm_cap: f64,
    /// 预测候选每补出一个未输入键的轻微惩罚。
    pub prediction_untyped_penalty: f64,
    /// 预测候选被选中时的用户计数权重。
    pub prediction_user_weight: f64,
    /// 用户选择计数带来的得分增益系数。
    pub user_boost: f64,
    /// 用户选择计数达到该值后进入高频候选优先。
    pub user_high_frequency_threshold: f64,
    /// 高频候选在原有用户增益之上追加的系数。
    pub user_high_frequency_boost: f64,
    /// 用户自组词的额外初始增益。
    pub user_word_boost: f64,
    /// 输入超过这个键数后开始自适应降低每状态 beam。
    pub long_input_threshold: usize,
    /// 长输入的每状态 beam 上限。
    pub long_input_k: usize,
    /// 多词候选的 LM 最低分；低于此值时作为低质量句子隐藏。
    pub sentence_lm_threshold: f64,
    /// 仅用于测试/调试：允许没有 LM 时保留多词候选。默认关闭。
    pub allow_multiword_without_lm: bool,
    /// LM 得分加入候选总分的权重。
    pub lm_weight: f64,
    /// 被跳过候选每次降低的用户计数。
    pub negative_feedback_weight: f64,
    /// 可选的 octagram `.gram` 词序列模型路径。
    pub language_model: Option<PathBuf>,
    /// 普通用户词从临时库晋升半永久库的考察次数阈值。
    pub user_word_promotion_threshold: f64,
    /// 疑似句子的用户词从临时库晋升半永久库的考察次数阈值（更严格）。
    pub sentence_word_promotion_threshold: f64,
    pub scoring: ScoringWeights,
}

impl Default for DecoderConfig {
    fn default() -> Self {
        Self {
            max_chars: 8,
            max_input_len: 32,
            max_candidates: 100,
            k_per_state: 128,
            max_words_per_base: 64,
            max_multiword_candidates: 20,
            max_partial_words: 5,
            partial_precision_weight: 0.1,
            personal_lm_enabled: false,
            personal_lm_weight: 0.1,
            personal_lm_context_len: 2,
            personal_lm_half_life_days: 90.0,
            personal_lm_min_pair_count: 1.0,
            personal_lm_cap: 2.0,
            prediction_untyped_penalty: 0.1,
            prediction_user_weight: 0.5,
            user_boost: 0.6,
            user_high_frequency_threshold: 2.0,
            user_high_frequency_boost: 0.8,
            user_word_boost: 1.0,
            long_input_threshold: 8,
            long_input_k: 32,
            sentence_lm_threshold: -8.0,
            allow_multiword_without_lm: false,
            lm_weight: 1.0,
            negative_feedback_weight: 0.2,
            language_model: None,
            user_word_promotion_threshold: 2.0,
            sentence_word_promotion_threshold: 8.0,
            scoring: ScoringWeights::default(),
        }
    }
}
