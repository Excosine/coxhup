#include <windows.h>

#include <cstdio>
#include <fstream>
#include <string>
#include <vector>

#include <rime_api.h>

namespace {

struct CandidateView {
  std::string text;
  std::string comment;
};

struct RimeProbe {
  RimeApi* api = nullptr;
  RimeSessionId session = 0;
  std::string schema;
};

bool LoadRimeApi(const char* dll_path, RimeProbe* probe) {
  HMODULE module = LoadLibraryA(dll_path);
  if (!module) {
    std::printf("FAIL: LoadLibrary(%s): %lu\n", dll_path, GetLastError());
    return false;
  }
  auto get_api = reinterpret_cast<RimeApi* (*)()>(
      GetProcAddress(module, "rime_get_api"));
  if (!get_api) {
    std::printf("FAIL: rime_get_api not found in %s\n", dll_path);
    return false;
  }
  probe->api = get_api();
  return probe->api != nullptr;
}

bool Init(RimeProbe* probe,
          const char* shared_data,
          const char* user_data,
          const char* schema) {
  RimeApi* rime = probe->api;
  RIME_STRUCT(RimeTraits, traits);
  traits.shared_data_dir = shared_data;
  traits.user_data_dir = user_data;
  traits.prebuilt_data_dir = shared_data;
  traits.app_name = "rime.coxhup.regression";
  traits.log_dir = "target/rime_regression_log";
  rime->setup(&traits);
  rime->initialize(nullptr);
  if (rime->start_maintenance(False)) {
    rime->join_maintenance_thread();
  }
  probe->session = rime->create_session();
  if (!probe->session) {
    std::printf("FAIL: create_session\n");
    return false;
  }
  probe->schema = schema;
  if (!rime->select_schema(probe->session, schema)) {
    std::printf("FAIL: select_schema(%s)\n", schema);
    return false;
  }
  return true;
}

bool GetCandidates(RimeProbe* probe, std::vector<CandidateView>* out) {
  out->clear();
  RIME_STRUCT(RimeContext, context);
  if (!probe->api->get_context(probe->session, &context)) {
    return false;
  }
  for (int i = 0; i < context.menu.num_candidates; ++i) {
    const RimeCandidate& candidate = context.menu.candidates[i];
    out->push_back({
        candidate.text ? candidate.text : "",
        candidate.comment ? candidate.comment : "",
    });
  }
  probe->api->free_context(&context);
  return true;
}

void Type(RimeProbe* probe, const char* keys) {
  probe->api->clear_composition(probe->session);
  probe->api->simulate_key_sequence(probe->session, keys);
}

bool Candidate(RimeProbe* probe,
               const char* keys,
               const char* text,
               const char* comment,
               std::vector<CandidateView>* candidates) {
  Type(probe, keys);
  if (!GetCandidates(probe, candidates)) {
    std::printf("FAIL: get_context for %s\n", keys);
    return false;
  }
  bool found = false;
  for (const auto& candidate : *candidates) {
    if (candidate.text == text &&
        (comment == nullptr || candidate.comment == comment)) {
      found = true;
      break;
    }
  }
  if (!found) {
    std::printf("FAIL: %s does not contain %s", keys, text);
    if (comment) {
      std::printf(" with comment %s", comment);
    }
    std::printf("\n");
    for (const auto& candidate : *candidates) {
      std::printf("  got: [%s] [%s]\n", candidate.text.c_str(),
                  candidate.comment.c_str());
    }
  }
  probe->api->clear_composition(probe->session);
  return found;
}

bool CandidateAbsent(RimeProbe* probe,
                     const char* keys,
                     const char* text,
                     std::vector<CandidateView>* candidates) {
  Type(probe, keys);
  if (!GetCandidates(probe, candidates)) {
    return false;
  }
  bool absent = true;
  for (const auto& candidate : *candidates) {
    if (candidate.text == text) {
      absent = false;
      break;
    }
  }
  if (!absent) {
    std::printf("FAIL: %s unexpectedly contains %s\n", keys, text);
  }
  probe->api->clear_composition(probe->session);
  return absent;
}

int FindCandidate(const std::vector<CandidateView>& candidates, const char* text) {
  for (size_t i = 0; i < candidates.size(); ++i) {
    if (candidates[i].text == text) {
      return static_cast<int>(i);
    }
  }
  return -1;
}

bool Commit(RimeProbe* probe, const char* expected) {
  RIME_STRUCT(RimeCommit, commit);
  if (!probe->api->get_commit(probe->session, &commit)) {
    std::printf("FAIL: expected commit %s, got nothing\n", expected);
    return false;
  }
  const std::string actual = commit.text ? commit.text : "";
  probe->api->free_commit(&commit);
  if (actual != expected) {
    std::printf("FAIL: commit expected %s got %s\n", expected, actual.c_str());
    return false;
  }
  return true;
}

bool SelectSingleCommit(RimeProbe* probe,
                        const char* keys,
                        const char* text,
                        const char* expected_commit) {
  Type(probe, keys);
  std::vector<CandidateView> candidates;
  if (!GetCandidates(probe, &candidates)) {
    return false;
  }
  const int index = FindCandidate(candidates, text);
  if (index < 0) {
    std::printf("FAIL: candidate %s not found for %s\n", text, keys);
    return false;
  }
  if (!probe->api->select_candidate(probe->session, index)) {
    std::printf("FAIL: select %s\n", text);
    return false;
  }
  return Commit(probe, expected_commit);
}

bool FileContains(const char* path, const char* needle) {
  std::ifstream file(path);
  const std::string text((std::istreambuf_iterator<char>(file)),
                         std::istreambuf_iterator<char>());
  if (text.find(needle) == std::string::npos) {
    std::printf("FAIL: %s does not contain %s\n", path, needle);
    return false;
  }
  return true;
}

bool FileNotContains(const char* path, const char* needle) {
  std::ifstream file(path);
  const std::string text((std::istreambuf_iterator<char>(file)),
                         std::istreambuf_iterator<char>());
  if (text.find(needle) != std::string::npos) {
    std::printf("FAIL: %s still contains %s\n", path, needle);
    return false;
  }
  return true;
}

bool ForgetHighlighted(RimeProbe* probe, const char* keys, const char* text,
                       const char* user_memory_path,
                       std::vector<CandidateView>* candidates) {
  Type(probe, keys);
  if (!GetCandidates(probe, candidates)) {
    return false;
  }
  const int index = FindCandidate(*candidates, text);
  if (index < 0) {
    std::printf("FAIL: forget target %s not found for %s\n", text, keys);
    return false;
  }
  if (!probe->api->highlight_candidate(probe->session, index)) {
    RIME_STRUCT(RimeContext, context);
    bool already_highlighted = false;
    if (probe->api->get_context(probe->session, &context)) {
      already_highlighted = context.menu.highlighted_candidate_index == index;
      probe->api->free_context(&context);
    }
    if (!already_highlighted) {
      std::printf("FAIL: highlight %s\n", text);
      return false;
    }
  }
  if (!probe->api->simulate_key_sequence(probe->session,
                                         "{Control+Shift+Delete}")) {
    std::printf("FAIL: simulate Control+Shift+Delete\n");
    return false;
  }
  probe->api->clear_composition(probe->session);
  return FileNotContains(user_memory_path, text);
}

bool PrefixSelect(RimeProbe* probe, const char* keys, const char* first,
                  const char* second, const char* expected_commit) {
  Type(probe, keys);
  std::vector<CandidateView> candidates;
  if (!GetCandidates(probe, &candidates)) {
    return false;
  }
  const int first_index = FindCandidate(candidates, first);
  if (first_index < 0) {
    std::printf("FAIL: prefix candidate %s not found\n", first);
    return false;
  }
  if (!probe->api->select_candidate(probe->session, first_index)) {
    std::printf("FAIL: select %s\n", first);
    return false;
  }
  if (!GetCandidates(probe, &candidates)) {
    return false;
  }
  const int second_index = FindCandidate(candidates, second);
  if (second_index < 0) {
    std::printf("FAIL: second candidate %s not found\n", second);
    for (const auto& candidate : candidates) {
      std::printf("  got: [%s] [%s]\n", candidate.text.c_str(),
                  candidate.comment.c_str());
    }
    return false;
  }
  if (!probe->api->select_candidate(probe->session, second_index)) {
    std::printf("FAIL: select %s\n", second);
    return false;
  }
  return Commit(probe, expected_commit);
}

}  // namespace

int main(int argc, char** argv) {
  if (argc < 6) {
    std::printf(
        "usage: rime_regression <rime.dll> <shared_data> <user_data> "
        "<schema> <user_memory_path>\n");
    return 2;
  }
  const char* dll_path = argv[1];
  const char* shared_data = argv[2];
  const char* user_data = argv[3];
  const char* schema = argv[4];
  const char* user_memory_path = argv[5];

  RimeProbe probe;
  if (!LoadRimeApi(dll_path, &probe) ||
      !Init(&probe, shared_data, user_data, schema)) {
    return 1;
  }

  int failures = 0;
  std::vector<CandidateView> candidates;

  if (!Candidate(&probe, "ni", "你", "r", &candidates)) {
    ++failures;
  }
  if (!Candidate(&probe, "qrli", "权利", nullptr, &candidates)) {
    ++failures;
  }
  if (!Candidate(&probe, "anbbb", "安", "-b", &candidates)) {
    ++failures;
  }
  if (!Candidate(&probe, "ksge", "空格", "m", &candidates)) {
    ++failures;
  }
  if (!Candidate(&probe, "uzvuddtu", "守株待兔", nullptr, &candidates)) {
    ++failures;
  }
  if (!Candidate(&probe, "qrml", "权利", "i", &candidates)) {
    ++failures;
  }
  if (!Candidate(&probe, "yiqinuli", "一起努力", nullptr, &candidates)) {
    ++failures;
  }
  if (!CandidateAbsent(&probe, "yiqinuli", "仪器努力", &candidates)) {
    ++failures;
  }
  if (!SelectSingleCommit(&probe, "ni", "你", "你")) {
    ++failures;
  }
  if (!SelectSingleCommit(&probe, "ni", "尼", "尼")) {
    ++failures;
  }
  if (!FileContains(user_memory_path, "C\t0.8\t你")) {
    ++failures;
  }
  if (!PrefixSelect(&probe, "anna", "安", "娜", "安娜")) {
    ++failures;
  }
  if (!PrefixSelect(&probe, "nihc", "你", "好", "你好")) {
    ++failures;
  }
  if (!PrefixSelect(&probe, "nihc", "你", "号", "你号")) {
    ++failures;
  }

  std::ifstream memory(user_memory_path);
  const std::string memory_text((std::istreambuf_iterator<char>(memory)),
                                std::istreambuf_iterator<char>());
  if (memory_text.find("你号") == std::string::npos ||
      memory_text.find("\nP\t") == std::string::npos) {
    std::printf("FAIL: user memory did not record provisional 你号\n");
    ++failures;
  }

  if (!ForgetHighlighted(&probe, "nihc", "你号", user_memory_path,
                         &candidates)) {
    std::printf("FAIL: candidate-window forget shortcut\n");
    ++failures;
  }

  probe.api->destroy_session(probe.session);
  probe.api->finalize();

  if (failures == 0) {
    std::printf("OK: Rime regression tests passed\n");
  } else {
    std::printf("FAIL: %d Rime regression test(s) failed\n", failures);
  }
  return failures == 0 ? 0 : 1;
}
