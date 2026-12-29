use super::user::LearningRecord;

/// 前端从后端拿到的候选视图。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub text: String,
    pub hint: Option<String>,
    /// 该候选消费了当前输入缓冲的多少个键。等于缓冲长度表示完整消费；
    /// 小于缓冲长度表示前端要把已选文本暂存、保留剩余输入继续组合。
    pub consumed: usize,
    /// 预测候选补出的音码键（例如 `qrml` 预测 `权力` 时补出 `i`）。
    /// 普通完整候选和前缀候选为 `None`。
    pub predicted: Option<String>,
    /// 该候选的分词（词 token 的文本序列），供用户记忆/后续评分使用。
    pub segments: Vec<String>,
    /// 该候选的基础双拼码（去掉形码），供用户自组词保存。
    pub base: Option<String>,
}

/// 前端到后端的接口：把当前输入和光标位置交给后端，拿回候选。
pub trait Backend {
    fn candidates(&self, input: &str) -> Vec<Candidate>;

    /// 带光标位置的候选查询。`caret` 是输入中的字节偏移，且应落在字符边界。
    /// 简单后端可以不关心光标；需要裁剪提示的后端覆盖这个方法。
    fn candidates_at(&self, input: &str, caret: usize) -> Vec<Candidate> {
        let _ = caret;
        self.candidates(input)
    }

    /// 一次完整组合上屏后，把选择信息交给后端学习。默认不记录。
    fn learn_commit(&self, _record: &LearningRecord) {}
}
