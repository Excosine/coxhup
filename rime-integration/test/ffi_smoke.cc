#include <windows.h>

#include <cstdio>

#include "coxhup.h"

int main(int argc, char** argv) {
  if (argc < 3) {
    std::printf("usage: ffi_smoke <coxhup.dll> <data_dir>\n");
    return 2;
  }
  HMODULE dll = LoadLibraryA(argv[1]);
  if (!dll) {
    std::printf("LoadLibrary failed: %lu\n", GetLastError());
    return 1;
  }
  auto open = reinterpret_cast<CoxhupSession* (*)(const char*, const char*)>(
      GetProcAddress(dll, "coxhup_open"));
  auto close = reinterpret_cast<void (*)(CoxhupSession*)>(
      GetProcAddress(dll, "coxhup_close"));
  auto query = reinterpret_cast<char* (*)(CoxhupSession*, const char*, size_t)>(
      GetProcAddress(dll, "coxhup_query"));
  auto free_string = reinterpret_cast<void (*)(char*)>(
      GetProcAddress(dll, "coxhup_free_string"));
  if (!open || !close || !query || !free_string) {
    std::printf("missing coxhup exports\n");
    FreeLibrary(dll);
    return 1;
  }

  CoxhupSession* session = open(argv[2], nullptr);
  if (!session) {
    std::printf("coxhup_open failed\n");
    FreeLibrary(dll);
    return 1;
  }
  char* result = query(session, "bi", 2);
  if (!result) {
    std::printf("coxhup_query failed\n");
    close(session);
    FreeLibrary(dll);
    return 1;
  }
  std::printf("%s", result);
  free_string(result);
  close(session);
  FreeLibrary(dll);
  return 0;
}
