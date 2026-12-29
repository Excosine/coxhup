-- coxhup Lua translator bridge for Rime's built-in librime-lua.
-- The native module exposes the Rust coxhup C ABI; this script adapts candidate
-- records to Rime Candidate objects and records commit selections.
--
-- Rime may construct the Lua translator more than once.  The Rust decoder is
-- expensive to load (large lexicon), so the session and the
-- context connections are cached at Lua-module scope and reused.

local state = {
  key = nil,
  bridge = nil,
  session = nil,
  context = nil,
  select_connection = nil,
  commit_connection = nil,
  history_size = 0,
  meta = {},
  last_selected = nil,
  max_input_len = 32,
  debug = false,
}

local function load_bridge(path)
  local loader, err = package.loadlib(path, "luaopen_coxhup_bridge")
  if not loader then
    return nil, err
  end
  local ok, module = pcall(loader)
  if not ok or type(module) ~= "table" then
    return nil, tostring(module)
  end
  return module
end

local function debug_log(message)
  if not state.debug then
    return
  end
  local base = os and os.getenv and os.getenv("TEMP")
  if not base then
    return
  end
  local file = io.open(base .. "/coxhup-learn.log", "a")
  if file then
    local stamp = os.date and os.date("%Y-%m-%d %H:%M:%S") or ""
    file:write(stamp .. " " .. tostring(message) .. "\n")
    file:close()
  end
end

local function candidate_key(input, start, end_pos, text)
  return tostring(input) .. "\0" .. tostring(start) .. ":" ..
      tostring(end_pos) .. ":" .. tostring(text)
end

local function find_chain(entries, full_input, input_len, committed, last_key)
  -- Rime allows editing the remaining input after a partial selection. Earlier
  -- selected candidates therefore keep an older input snapshot; match the chain
  -- by start/end/text instead of requiring every entry to have full_input.
  local by_start = {}
  for _, entry in ipairs(entries) do
    -- A single candidate that already consumes the whole input must not hide a
    -- real multi-step selection (for example an'bo -> 安 + 柏). It is still
    -- considered as a fallback below when no split chain exists.
    local whole_input_candidate = entry.start == 0 and entry.end_pos == input_len
    if entry.start < entry.end_pos and entry.end_pos <= input_len and
        not whole_input_candidate then
      by_start[entry.start] = by_start[entry.start] or {}
      table.insert(by_start[entry.start], entry)
    end
  end

  local function dfs(pos, offset, limit, target)
    if pos == limit then
      if offset == #target then
        return {}
      end
      return nil
    end
    local list = by_start[pos]
    if not list then
      return nil
    end
    for _, entry in ipairs(list) do
      if entry.end_pos <= limit then
        local segment = target:sub(offset + 1, offset + #entry.text)
        if segment == entry.text then
          local rest = dfs(entry.end_pos, offset + #entry.text, limit, target)
          if rest then
            table.insert(rest, 1, entry)
            return rest
          end
        end
      end
    end
    return nil
  end

  if last_key then
    local last = nil
    for _, entry in ipairs(entries) do
      if entry.key == last_key then
        last = entry
        break
      end
    end
    if last and last.input == full_input and last.end_pos == input_len and
        #last.text <= #committed then
      local prefix_len = #committed - #last.text
      if committed:sub(prefix_len + 1) == last.text then
        local prefix = committed:sub(1, prefix_len)
        local chain = dfs(0, 0, last.start, prefix)
        if chain then
          table.insert(chain, last)
          return chain
        end
      end
    end
  end

  local chain = dfs(0, 0, input_len, committed)
  if chain then
    return chain
  end
  for _, entry in ipairs(entries) do
    if entry.input == full_input and entry.start == 0 and
        entry.end_pos == input_len and entry.text == committed then
      return {entry}
    end
  end
  return nil
end

local function learn_commit(ctx)
  local full_input = ctx.input or ""
  local history = ctx.commit_history
  local history_size = history and history.size or 0
  debug_log(string.format("commit_event input=[%s] history=%d stored=%d",
    full_input, history_size, state.history_size or 0))
  -- Rime's commit_history size is not monotonic across compositions (it can
  -- restart at 1), so do not use history.size > state.history_size to decide
  -- whether this notifier invocation is a new commit. commit_notifier itself
  -- only fires for a commit.
  if history then
    local record = history:back()
    debug_log(string.format("commit input=[%s] history=%d record=%s type=%s last=%s",
      full_input, history_size, tostring(record and record.text),
      tostring(record and record.type), tostring(state.last_selected)))
    if record and record.type == "coxhup" and full_input ~= "" then
      local entries = {}
      for _, meta in pairs(state.meta or {}) do
        table.insert(entries, meta)
      end
      local chain = find_chain(entries, full_input, #full_input,
        record.text, state.last_selected)
      debug_log(string.format("chain=%s", chain and tostring(#chain) or "nil"))
      if chain then
        for _, entry in ipairs(chain) do
          debug_log(string.format("step text=%s start=%s end=%s input=[%s]",
            entry.text, tostring(entry.start), tostring(entry.end_pos),
            entry.input))
        end
        local committed = {}
        local selections = {}
        for _, entry in ipairs(chain) do
          table.insert(committed, entry.text)
          table.insert(selections, table.concat({
            entry.text,
            table.concat(entry.segments, "|"),
            tostring(entry.consumed),
            entry.predicted or "",
            tostring(entry.rank or 0),
            entry.base or "",
          }, "\t"))
        end
        local learn_result = state.bridge.learn(state.session, full_input,
          table.concat(committed), table.concat(selections, "\n"))
        debug_log(string.format("learn_result=%s", tostring(learn_result)))

        local selected_keys = {}
        local selected_texts = {}
        local selected_by_start = {}
        for _, entry in ipairs(chain) do
          selected_keys[entry.key] = true
          selected_texts[entry.text] = true
          selected_by_start[entry.start] = entry
        end
        local rejected = {}
        for _, entry in ipairs(entries) do
          local selected = selected_by_start[entry.start]
          if selected and entry.input == full_input and entry.rank and
              selected.rank and entry.rank < selected.rank and
              not selected_keys[entry.key] and not selected_texts[entry.text] then
            rejected[entry.text] = true
          end
        end
        local rejected_list = {}
        for text in pairs(rejected) do
          table.insert(rejected_list, text)
        end
        table.sort(rejected_list)
        if #rejected_list > 0 then
          state.bridge.reject(state.session, table.concat(rejected_list, "\n"))
        end
      end
    end
    state.history_size = history_size
  end
  state.meta = {}
  state.last_selected = nil
end

local function is_absolute_path(path)
  return path:match("^[A-Za-z]:[\\/]") or path:match("^[\\/]")
end

local function init(env)
  local config = env.engine.schema.config
  if config.get_bool then
    state.debug = config:get_bool("coxhup/debug_log") == true
  end
  debug_log(string.format("init debug=%s user_memory=%s",
    tostring(state.debug), tostring(config:get_string("coxhup/user_memory"))))
  local bridge_path = config:get_string("coxhup/bridge")
  local data_dir = config:get_string("coxhup/data_dir")
  local rust_dll = config:get_string("coxhup/rust_dll")
  if not bridge_path or not data_dir or not rust_dll then
    if log and log.error then
      log.error("coxhup: missing coxhup/bridge, coxhup/data_dir or coxhup/rust_dll")
    end
    return
  end

  -- Package schemas may use paths relative to the Rime user directory.
  local user_dir = nil
  if rime_api and rime_api.get_user_data_dir then
    user_dir = rime_api.get_user_data_dir()
  end
  local function resolve(path)
    if not path or path == "" or is_absolute_path(path) then
      return path
    end
    if not user_dir or user_dir == "" then
      return path
    end
    return user_dir .. "/" .. path:gsub("\\", "/")
  end
  bridge_path = resolve(bridge_path)
  data_dir = resolve(data_dir)
  rust_dll = resolve(rust_dll)

  local lm_file = io.open(data_dir .. "/lm.gram", "rb")
  if lm_file then
    lm_file:close()
  elseif log and log.warning then
    log.warning("coxhup: 未找到 LM 模型 " .. data_dir ..
      "/lm.gram；多词候选将隐藏")
  end

  local user_memory = resolve(config:get_string("coxhup/user_memory"))
  -- Test/CI override; production normally uses the schema path.
  local env_user_memory =
      os and os.getenv and os.getenv("COXHUP_USER_MEMORY")
  if env_user_memory and #env_user_memory > 0 then
    user_memory = env_user_memory
  end

  local personal_lm = false
  if config.get_bool then
    personal_lm = config:get_bool("coxhup/personal_lm") == true
  end
  -- The Rust decoder is opened through the existing bridge, so communicate the
  -- one schema boolean through a tiny marker file in the data directory.
  local marker_path = data_dir .. "/personal_lm.enabled"
  local marker_file = io.open(marker_path, "w")
  if marker_file then
    marker_file:write(personal_lm and "1" or "0")
    marker_file:close()
  else
    personal_lm = false
    if log and log.warning then
      log.warning("coxhup: 无法写入个人语言模型开关 " .. marker_path)
    end
  end
  debug_log(string.format("personal_lm=%s", tostring(personal_lm)))

  local key = table.concat({
    bridge_path, data_dir, rust_dll, user_memory or "",
    tostring(personal_lm),
  }, "\0")
  if state.key ~= key then
    if state.bridge and state.session then
      state.bridge.close(state.session)
    end
    local module, err = load_bridge(bridge_path)
    if not module then
      if log and log.error then
        log.error("coxhup: failed to load bridge: " .. tostring(err))
      end
      return
    end
    local session, open_err = module.open(data_dir, user_memory, rust_dll)
    if not session then
      if log and log.error then
        log.error("coxhup: failed to open decoder: " .. tostring(open_err))
      end
      return
    end
    state.key = key
    state.bridge = module
    state.session = session
  end

  local context = env.engine.context
  if context then
    local changed = state.context ~= context
    -- The translator can be re-initialized more than once for the same Rime
    -- context. Rime may drop the old notifier subscriptions at that point, so
    -- reattach them on every init; otherwise commits silently stop learning
    -- until the next full restart.
    if state.select_connection then
      state.select_connection:disconnect()
    end
    if state.commit_connection then
      state.commit_connection:disconnect()
    end
    state.context = context
    if changed then
      state.history_size = context.commit_history.size
      state.meta = {}
      state.last_selected = nil
    end
    debug_log(string.format("init_context changed=%s context=%s",
      tostring(changed), tostring(context)))
    state.select_connection = context.select_notifier:connect(
      function(ctx)
        local selected = ctx:get_selected_candidate()
        if not selected then
          return
        end
        local full_input = ctx.input or ""
        local key_name =
            candidate_key(full_input, selected.start, selected._end, selected.text)
        debug_log(string.format("post_select input=[%s] text=%s start=%s end=%s known=%s",
          full_input, selected.text, tostring(selected.start),
          tostring(selected._end), tostring(state.meta[key_name] ~= nil)))
        if state.meta[key_name] then
          state.last_selected = key_name
        end
      end)
    state.commit_connection = context.commit_notifier:connect(
      function(ctx)
        debug_log("commit_notifier")
        if state.session then
          learn_commit(ctx)
        end
      end)
  end
end

local function translate(input, seg, env)
  if not state.bridge or not state.session or input == "" then
    return
  end
  local caret = #input
  local context = env.engine and env.engine.context
  if context then
    local global_caret = context.caret_pos
    if global_caret and global_caret >= seg.start and
        global_caret <= seg.start + #input then
      caret = global_caret - seg.start
    end
  end
  local rows = state.bridge.query(state.session, input, caret)
  if not rows then
    return
  end
  local full_input = context and context.input or input
  local partial_state = #full_input > 0 and caret < #full_input
  debug_log(string.format("translate input=[%s] caret=%s rows=%d partial_state=%s",
    full_input, tostring(caret), #rows, tostring(partial_state)))
  for _, row in ipairs(rows) do
    local consumed = row.consumed
    if consumed > #input then
      consumed = #input
    end
    local comment = row.hint or ""
    local start_pos = seg.start
    local end_pos = seg.start + consumed
    local key = candidate_key(full_input, start_pos, end_pos, row.text)
    state.meta[key] = {
      key = key,
      input = full_input,
      start = start_pos,
      end_pos = end_pos,
      text = row.text,
      segments = row.segments,
      consumed = consumed,
      predicted = row.predicted,
      rank = row.rank,
      base = row.base,
    }
    yield(Candidate("coxhup", start_pos, end_pos, row.text, comment))
  end
end

local function processor_init(env)
end

local function processor_func(key, env)
  if key:release() or key:alt() or not key:ctrl() or not key:shift() then
    return 2
  end
  if not key:repr():lower():find("delete", 1, true) then
    return 2
  end
  local ctx = env.engine and env.engine.context
  if not ctx or not ctx:has_menu() then
    return 2
  end
  local selected = ctx:get_selected_candidate()
  if not selected then
    return 2
  end
  local full_input = ctx.input or ""
  local key_name = candidate_key(full_input, selected.start, selected._end,
    selected.text)
  if not state.meta[key_name] then
    return 2
  end
  if not state.bridge or not state.session or not state.bridge.forget then
    return 2
  end
  local changed = state.bridge.forget(state.session, selected.text)
  if not changed then
    return 2
  end
  state.meta[key_name] = nil
  state.last_selected = nil
  ctx:refresh_non_confirmed_composition()
  return 1
end

local function limit_init(env)
  local limit = 32
  local config = env.engine and env.engine.schema and env.engine.schema.config
  if config and config.get_int then
    local configured = config:get_int("coxhup/max_input_len")
    if configured and configured > 0 then
      limit = configured
    end
  end
  state.max_input_len = limit
end

local function limit_func(key, env)
  if key:release() or key:ctrl() or key:alt() or key:super() then
    return 2
  end
  local ctx = env.engine and env.engine.context
  if not ctx then
    return 2
  end
  local input = ctx.input or ""
  if #input < state.max_input_len then
    return 2
  end
  local ch = key.keycode
  -- 只拦拼写字母和分隔符；空格、数字、方向键和编辑键必须继续可用。
  if (ch >= 0x61 and ch <= 0x7a) or ch == 0x27 then
    return 1
  end
  return 2
end

local function fini(env)
  -- Keep the Rust session alive: Rime may construct this translator again.
  -- Sessions are replaced in init() when the configured paths change.
end

return {
  init = init,
  func = translate,
  fini = fini,
  processor = {
    init = processor_init,
    func = processor_func,
  },
  limit = {
    init = limit_init,
    func = limit_func,
  },
}
