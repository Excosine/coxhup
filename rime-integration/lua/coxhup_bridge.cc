#include <cstdlib>
#include <cstring>
#include <new>
#include <string>
#include <vector>

#include <windows.h>

extern "C" {
#include <lua.h>
#include <lauxlib.h>
}

#include "coxhup.h"

namespace {

using OpenFn = CoxhupSession* (*)(const char*, const char*);
using CloseFn = void (*)(CoxhupSession*);
using QueryFn = char* (*)(CoxhupSession*, const char*, size_t);
using LearnFn = void (*)(CoxhupSession*, const char*, const char*, const char*);
using RejectFn = void (*)(CoxhupSession*, const char*);
using ForgetFn = int (*)(CoxhupSession*, const char*);
using FreeFn = void (*)(char*);

struct RustApi {
  HMODULE module = nullptr;
  OpenFn open = nullptr;
  CloseFn close = nullptr;
  QueryFn query = nullptr;
  LearnFn learn = nullptr;
  RejectFn reject = nullptr;
  ForgetFn forget = nullptr;
  FreeFn free_string = nullptr;
};

RustApi& Api() {
  static RustApi api;
  return api;
}

bool LoadRust(const char* path, std::string* error) {
  auto& api = Api();
  if (api.module) {
    return true;
  }
  api.module = LoadLibraryA(path);
  if (!api.module) {
    *error = "LoadLibrary failed for " + std::string(path);
    return false;
  }
  api.open = reinterpret_cast<OpenFn>(GetProcAddress(api.module, "coxhup_open"));
  api.close = reinterpret_cast<CloseFn>(GetProcAddress(api.module, "coxhup_close"));
  api.query = reinterpret_cast<QueryFn>(GetProcAddress(api.module, "coxhup_query"));
  api.learn = reinterpret_cast<LearnFn>(GetProcAddress(api.module, "coxhup_learn_commit"));
  api.reject =
      reinterpret_cast<RejectFn>(GetProcAddress(api.module, "coxhup_learn_rejection"));
  api.forget =
      reinterpret_cast<ForgetFn>(GetProcAddress(api.module, "coxhup_forget_candidate"));
  api.free_string =
      reinterpret_cast<FreeFn>(GetProcAddress(api.module, "coxhup_free_string"));
  if (!api.open || !api.close || !api.query || !api.learn || !api.reject ||
      !api.forget || !api.free_string) {
    *error = "missing coxhup exports in " + std::string(path);
    return false;
  }
  return true;
}

struct BridgeHandle {
  CoxhupSession* session = nullptr;
};

constexpr const char* kHandleMeta = "coxhup_bridge.handle";

BridgeHandle* CheckHandle(lua_State* L, int index) {
  return static_cast<BridgeHandle*>(luaL_checkudata(L, index, kHandleMeta));
}

std::vector<std::string> Split(const std::string& value, char separator) {
  std::vector<std::string> parts;
  size_t start = 0;
  while (true) {
    const size_t end = value.find(separator, start);
    if (end == std::string::npos) {
      parts.push_back(value.substr(start));
      break;
    }
    parts.push_back(value.substr(start, end - start));
    start = end + 1;
  }
  return parts;
}

int l_gc(lua_State* L) {
  auto* handle = static_cast<BridgeHandle*>(luaL_checkudata(L, 1, kHandleMeta));
  if (handle->session) {
    Api().close(handle->session);
    handle->session = nullptr;
  }
  return 0;
}

int l_close(lua_State* L) {
  return l_gc(L);
}

int l_open(lua_State* L) {
  const char* data_dir = luaL_checkstring(L, 1);
  const char* user_memory = lua_isnoneornil(L, 2) ? nullptr : luaL_checkstring(L, 2);
  const char* rust_dll = luaL_checkstring(L, 3);
  auto* handle =
      static_cast<BridgeHandle*>(lua_newuserdatauv(L, sizeof(BridgeHandle), 0));
  new (handle) BridgeHandle();
  luaL_getmetatable(L, kHandleMeta);
  lua_setmetatable(L, -2);
  std::string error;
  if (!LoadRust(rust_dll, &error)) {
    lua_pushnil(L);
    lua_pushlstring(L, error.data(), error.size());
    return 2;
  }
  handle->session = Api().open(data_dir, user_memory);
  if (!handle->session) {
    lua_pushnil(L);
    lua_pushstring(L, "coxhup_open failed");
    return 2;
  }
  return 1;
}

int l_query(lua_State* L) {
  auto* handle = CheckHandle(L, 1);
  const char* input = luaL_checkstring(L, 2);
  const size_t caret =
      static_cast<size_t>(luaL_optinteger(L, 3, static_cast<lua_Integer>(std::strlen(input))));
  if (!handle->session) {
    lua_pushnil(L);
    return 1;
  }
  char* raw = Api().query(handle->session, input, caret);
  if (!raw) {
    lua_pushnil(L);
    return 1;
  }

  lua_createtable(L, 0, 0);
  int index = 1;
  const char* cursor = raw;
  while (*cursor) {
    const char* end = std::strchr(cursor, '\n');
    std::string line;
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
    const std::vector<std::string> fields = Split(line, '\t');
    if (fields.size() < 6) {
      continue;
    }
    const std::string& text = fields[0];
    if (text.empty()) {
      continue;
    }
    lua_createtable(L, 0, 7);
    lua_pushlstring(L, text.data(), text.size());
    lua_setfield(L, -2, "text");
    lua_pushlstring(L, fields[1].data(), fields[1].size());
    lua_setfield(L, -2, "hint");
    size_t consumed = input ? std::strlen(input) : 0;
    try {
      consumed = static_cast<size_t>(std::stoull(fields[2]));
    } catch (...) {
    }
    lua_pushinteger(L, static_cast<lua_Integer>(consumed));
    lua_setfield(L, -2, "consumed");
    lua_pushlstring(L, fields[3].data(), fields[3].size());
    lua_setfield(L, -2, "predicted");
    const std::vector<std::string> segments = Split(fields[4], '|');
    lua_createtable(L, static_cast<int>(segments.size()), 0);
    for (size_t i = 0; i < segments.size(); ++i) {
      lua_pushlstring(L, segments[i].data(), segments[i].size());
      lua_rawseti(L, -2, static_cast<lua_Integer>(i + 1));
    }
    lua_setfield(L, -2, "segments");
    lua_pushlstring(L, fields[5].data(), fields[5].size());
    lua_setfield(L, -2, "base");
    lua_pushinteger(L, index - 1);
    lua_setfield(L, -2, "rank");
    lua_rawseti(L, -2, index);
    ++index;
  }
  Api().free_string(raw);
  return 1;
}

int l_learn(lua_State* L) {
  auto* handle = CheckHandle(L, 1);
  const char* input = luaL_checkstring(L, 2);
  const char* text = luaL_checkstring(L, 3);
  const char* selections = luaL_checkstring(L, 4);
  if (handle->session) {
    Api().learn(handle->session, input, text, selections);
  }
  return 0;
}

int l_reject(lua_State* L) {
  auto* handle = CheckHandle(L, 1);
  const char* texts = luaL_checkstring(L, 2);
  if (handle->session) {
    Api().reject(handle->session, texts);
  }
  return 0;
}

int l_forget(lua_State* L) {
  auto* handle = CheckHandle(L, 1);
  const char* text = luaL_checkstring(L, 2);
  int changed = 0;
  if (handle->session) {
    changed = Api().forget(handle->session, text);
  }
  lua_pushboolean(L, changed != 0);
  return 1;
}

const luaL_Reg kFunctions[] = {
    {"open", l_open},
    {"query", l_query},
    {"learn", l_learn},
    {"reject", l_reject},
    {"forget", l_forget},
    {"close", l_close},
    {nullptr, nullptr},
};

}  // namespace

extern "C" __declspec(dllexport) int luaopen_coxhup_bridge(lua_State* L) {
  luaL_newmetatable(L, kHandleMeta);
  lua_pushcfunction(L, l_gc);
  lua_setfield(L, -2, "__gc");
  lua_pop(L, 1);
  luaL_newlib(L, kFunctions);
  return 1;
}
