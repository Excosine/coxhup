#include <algorithm>
#include <cctype>
#include <cstdlib>
#include <cstring>
#include <string>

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

void SplitRecord(const std::string& line,
                 std::string* text,
                 std::string* hint,
                 std::string* consumed,
                 std::string* predicted) {
  const size_t p1 = line.find('\t');
  const size_t p2 = p1 == std::string::npos ? std::string::npos : line.find('\t', p1 + 1);
  const size_t p3 = p2 == std::string::npos ? std::string::npos : line.find('\t', p2 + 1);
  if (p1 == std::string::npos || p2 == std::string::npos || p3 == std::string::npos) {
    return;
  }
  *text = line.substr(0, p1);
  *hint = line.substr(p1 + 1, p2 - p1 - 1);
  *consumed = line.substr(p2 + 1, p3 - p2 - 1);
  *predicted = line.substr(p3 + 1);
}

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
      session_ = coxhup_open(data_dir.c_str(),
                             user_memory.empty() ? nullptr : user_memory.c_str());
    }
  }

  ~CoxhupTranslator() override {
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
      SplitRecord(line, &text, &hint, &consumed_text, &predicted);
      if (text.empty()) {
        continue;
      }
      size_t consumed = input.size();
      try {
        size_t parsed = std::stoull(consumed_text);
        consumed = std::min(parsed, input.size());
      } catch (...) {
        // A malformed record falls back to consuming the active segment.
      }
      const std::string comment = hint.empty() ? std::string() : "(" + hint + ")";
      auto candidate = rime::New<rime::SimpleCandidate>(
          "coxhup", segment.start, segment.start + consumed, text, comment);
      translation->Append(candidate);
    }
    coxhup_free_string(raw);

    if (translation->exhausted()) {
      return nullptr;
    }
    return translation;
  }

 private:
  CoxhupSession* session_ = nullptr;
};

}  // namespace

static void rime_coxhup_initialize() {
  rime::Registry::instance().Register(
      "coxhup_translator", new rime::Component<CoxhupTranslator>);
}

static void rime_coxhup_finalize() {}

RIME_REGISTER_MODULE(coxhup)
