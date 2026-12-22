#include <algorithm>
#include <cctype>
#include <cstdlib>
#include <cstring>
#include <string>
#include <utility>
#include <vector>

#include <rime/candidate.h>
#include <rime/component.h>
#include <rime/config.h>
#include <rime/context.h>
#include <rime/engine.h>
#include <rime/registry.h>
#include <rime/schema.h>
#include <rime/segmentation.h>
#include <rime/translation.h>
#include <rime/translator.h>
#include <rime_api.h>

#include "coxhup.h"

namespace {

std::string GetEnv(const char* name) {
  const char* value = std::getenv(name);
  return value ? std::string(value) : std::string();
}

std::string Join(const std::vector<std::string>& parts, char separator) {
  std::string out;
  for (size_t i = 0; i < parts.size(); ++i) {
    if (i) {
      out.push_back(separator);
    }
    out += parts[i];
  }
  return out;
}

void SplitRecord(const std::string& line,
                 std::string* text,
                 std::string* hint,
                 std::string* consumed,
                 std::string* predicted,
                 std::string* segments,
                 std::string* base) {
  std::vector<std::string> fields;
  size_t start = 0;
  while (true) {
    const size_t end = line.find('\t', start);
    if (end == std::string::npos) {
      fields.push_back(line.substr(start));
      break;
    }
    fields.push_back(line.substr(start, end - start));
    start = end + 1;
  }
  if (fields.size() < 6) {
    return;
  }
  *text = fields[0];
  *hint = fields[1];
  *consumed = fields[2];
  *predicted = fields[3];
  *segments = fields[4];
  *base = fields[5];
}

class CoxhupCandidate : public rime::SimpleCandidate {
 public:
  CoxhupCandidate(size_t start,
                  size_t end,
                  const std::string& text,
                  const std::string& comment,
                  std::string base,
                  std::string predicted,
                  std::vector<std::string> segments,
                  size_t consumed,
                  size_t rank)
      : rime::SimpleCandidate("coxhup", start, end, text, comment),
        base_(std::move(base)),
        predicted_(std::move(predicted)),
        segments_(std::move(segments)),
        consumed_(consumed),
        rank_(rank) {}

  const std::string& base() const { return base_; }
  const std::string& predicted() const { return predicted_; }
  const std::vector<std::string>& segments() const { return segments_; }
  size_t consumed() const { return consumed_; }
  size_t rank() const { return rank_; }

 private:
  std::string base_;
  std::string predicted_;
  std::vector<std::string> segments_;
  size_t consumed_ = 0;
  size_t rank_ = 0;
};

class CoxhupTranslator : public rime::Translator {
 public:
  explicit CoxhupTranslator(const rime::Ticket& ticket)
      : rime::Translator(ticket) {
    std::string data_dir;
    std::string user_memory;
    if (engine_ && engine_->schema() && engine_->schema()->config()) {
      auto* config = engine_->schema()->config();
      const std::string ns = name_space_.empty() ? "coxhup" : name_space_;
      config->GetString(ns + "/data_dir", &data_dir);
      config->GetString(ns + "/user_memory", &user_memory);
    }
    if (data_dir.empty()) {
      data_dir = GetEnv("COXHUP_DATA_DIR");
    }
    if (user_memory.empty()) {
      user_memory = GetEnv("COXHUP_USER_MEMORY");
    }
    if (!data_dir.empty()) {
      session_ = coxhup_open(
          data_dir.c_str(), user_memory.empty() ? nullptr : user_memory.c_str());
    }
    if (engine_ && engine_->context()) {
      commit_connection_ = engine_->context()->commit_notifier().connect(
          [this](rime::Context* ctx) { OnCommit(ctx); });
    }
  }

  ~CoxhupTranslator() override {
    commit_connection_.disconnect();
    if (session_) {
      coxhup_close(session_);
    }
  }

  rime::an<rime::Translation> Query(const rime::string& input,
                                    const rime::Segment& segment) override {
    if (!session_ || input.empty()) {
      return nullptr;
    }

    size_t caret = input.size();
    if (engine_ && engine_->context()) {
      const size_t global_caret = engine_->context()->caret_pos();
      if (global_caret >= segment.start &&
          global_caret <= segment.start + input.size()) {
        caret = global_caret - segment.start;
      }
    }

    char* raw = coxhup_query(session_, input.c_str(), caret);
    if (!raw) {
      return nullptr;
    }

    auto translation = rime::New<rime::FifoTranslation>();
    std::string line;
    std::string text;
    std::string hint;
    std::string consumed_text;
    std::string predicted;
    std::string segments_text;
    std::string base;
    size_t rank = 0;
    const char* cursor = raw;
    while (*cursor) {
      const char* end = std::strchr(cursor, '\n');
      if (!end) {
        line = cursor;
        cursor += line.size();
      } else {
        line.assign(cursor, end - cursor);
        cursor = end + 1;
      }
      if (!line.empty() && line.back() == '\r') {
        line.pop_back();
      }
      SplitRecord(line, &text, &hint, &consumed_text, &predicted, &segments_text,
                  &base);
      if (text.empty()) {
        continue;
      }
      size_t consumed = input.size();
      try {
        const size_t parsed = std::stoull(consumed_text);
        consumed = std::min(parsed, input.size());
      } catch (...) {
        // A malformed record falls back to consuming the active segment.
      }
      std::vector<std::string> segments;
      if (!segments_text.empty()) {
        size_t start = 0;
        while (true) {
          const size_t end = segments_text.find('|', start);
          if (end == std::string::npos) {
            segments.push_back(segments_text.substr(start));
            break;
          }
          segments.push_back(segments_text.substr(start, end - start));
          start = end + 1;
        }
      } else {
        segments.push_back(text);
      }
      const std::string comment = hint.empty() ? std::string() : "(" + hint + ")";
      auto candidate = rime::New<CoxhupCandidate>(
          segment.start, segment.start + consumed, text, comment, base, predicted,
          segments, consumed, rank++);
      translation->Append(candidate);
    }
    coxhup_free_string(raw);

    if (translation->exhausted()) {
      return nullptr;
    }
    return translation;
  }

 private:
  void OnCommit(rime::Context* ctx) {
    if (!session_ || !ctx || ctx->input().empty() ||
        ctx->get_option("private_mode")) {
      return;
    }
    std::string committed_text;
    std::string selections;
    for (const auto& seg : ctx->composition()) {
      auto selected =
          rime::Candidate::GetGenuineCandidate(seg.GetSelectedCandidate());
      auto* candidate = dynamic_cast<CoxhupCandidate*>(selected.get());
      if (!candidate) {
        continue;
      }
      committed_text += candidate->text();
      selections += candidate->text();
      selections.push_back('\t');
      selections += Join(candidate->segments(), '|');
      selections.push_back('\t');
      selections += std::to_string(candidate->consumed());
      selections.push_back('\t');
      selections += candidate->predicted();
      selections.push_back('\t');
      selections += std::to_string(candidate->rank());
      selections.push_back('\t');
      selections += candidate->base();
      selections.push_back('\n');
    }
    if (selections.empty()) {
      return;
    }
    coxhup_learn_commit(session_, ctx->input().c_str(), committed_text.c_str(),
                        selections.c_str());
  }

  CoxhupSession* session_ = nullptr;
  rime::connection commit_connection_;
};

}  // namespace

static void rime_coxhup_initialize() {
  rime::Registry::instance().Register(
      "coxhup_translator", new rime::Component<CoxhupTranslator>);
}

static void rime_coxhup_finalize() {}

RIME_REGISTER_MODULE(coxhup)
