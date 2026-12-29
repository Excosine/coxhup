use super::*;

impl Decoder {
    pub fn forget_candidate(&self, text: &str) -> bool {
        if text.is_empty() {
            return false;
        }
        let changed = {
            let mut user = self.user.borrow_mut();
            let removed_word = user.remove_word(text);
            let removed_count = user.remove_count(text);
            removed_word || removed_count
        };
        if changed {
            if let Some(path) = &self.user_path {
                let user = self.user.borrow();
                if let Err(e) = user.save(path) {
                    eprintln!("保存用户记忆失败: {e}");
                }
            }
            if self.config.personal_lm_enabled {
                self.personal_lm.borrow_mut().forget(text);
                if let Some(path) = &self.personal_lm_path {
                    if let Err(e) = self.personal_lm.borrow().save(path) {
                        eprintln!("保存个人语言模型失败: {e}");
                    }
                }
            }
        }
        changed
    }
    pub fn learn_rejection(&self, texts: &[String]) {
        if texts.is_empty() {
            return;
        }
        let mut user = self.user.borrow_mut();
        for text in texts {
            user.penalize(text, self.config.negative_feedback_weight);
        }
        if let Some(path) = &self.user_path {
            if let Err(e) = user.save(path) {
                eprintln!("保存用户记忆失败: {e}");
            }
        }
    }
}

impl Decoder {
    pub(crate) fn learn_commit_record(&self, record: &LearningRecord) {
        let mut user = self.user.borrow_mut();
        for step in &record.selections {
            // 第一版反馈：越靠前的候选（排名越小）贡献越大；翻页/跳过暂未参与。
            let mut weight = match step.rank {
                Some(0) => 1.0,
                Some(rank) if rank < 10 => 0.8,
                Some(_) => 0.5,
                None => 1.0,
            };
            if step.predicted.is_some() {
                weight *= self.config.prediction_user_weight;
            }
            user.bump_weighted(&step.text, weight);
            // 单步选中临时用户词也算一次考察；不因此新建用户词。
            user.observe_user_word(
                &step.text,
                step.base.as_deref(),
                self.config.user_word_promotion_threshold,
                self.config.sentence_word_promotion_threshold,
            );
        }
        // 多步组合，或手动分词后一次选中的多段完整候选，都作为一个整体
        // 记录完整文本；单步普通候选不重复加一。手动完整候选的 step.text
        // 已经等于 record.text，因此只对真正的多步链额外累加一次。
        let manual_composite = record.selections.len() == 1
            && record
                .selections
                .first()
                .is_some_and(|step| step.segments.len() > 1);
        let composite = record.selections.len() > 1 || manual_composite;
        if record.selections.len() > 1 {
            user.bump(&record.text);
        }

        // 多步/手动多段组出来的词没有直接命中基础词表时，保存为用户自组词；
        // 它使用各步实际消费的基础码（去掉形码）拼接。
        if composite {
            let mut base = String::new();
            let mut all_have_base = true;
            for step in &record.selections {
                match &step.base {
                    Some(part) => base.push_str(part),
                    None => {
                        all_have_base = false;
                        break;
                    }
                }
            }
            if all_have_base
                && !base.is_empty()
                && !self
                    .lexicon
                    .words_for_base(&base)
                    .iter()
                    .any(|word| word.text == record.text)
            {
                // 多步组出的较长组合、或某一步本身已是多词，先视为疑似句子：
                // 先进入临时库，且晋升半永久库需要更多次考察。
                let suspected_sentence = record.text.chars().count() > 2
                    || record.selections.iter().any(|step| step.segments.len() > 1);
                user.record_user_word(
                    &record.text,
                    &base,
                    suspected_sentence,
                    self.config.user_word_promotion_threshold,
                    self.config.sentence_word_promotion_threshold,
                );
            }
        }

        if let Some(path) = &self.user_path {
            if let Err(e) = user.save(path) {
                eprintln!("保存用户记忆失败: {e}");
            }
        }

        if self.config.personal_lm_enabled {
            let mut words = Vec::new();
            for step in &record.selections {
                words.extend(
                    step.segments
                        .iter()
                        .filter(|word| !word.is_empty())
                        .cloned(),
                );
            }
            if words.is_empty() && !record.text.is_empty() {
                words.push(record.text.clone());
            }
            if !words.is_empty() {
                self.personal_lm.borrow_mut().observe(
                    &words,
                    now_seconds(),
                    self.config.personal_lm_half_life_days,
                    self.config.personal_lm_context_len,
                );
                if let Some(path) = &self.personal_lm_path {
                    let personal = self.personal_lm.borrow();
                    if let Err(e) = personal.save(path) {
                        eprintln!("保存个人语言模型失败: {e}");
                    }
                }
            }
        }
    }
}
