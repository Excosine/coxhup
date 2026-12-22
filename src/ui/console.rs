//! Windows 控制台上的逐键交互前端（无第三方依赖）。
//!
//! 只负责读取按键、维护 `VirtualIme` 状态并重绘界面；不做系统级输入法绑定。

use std::ffi::c_void;
use std::io::{self, Write};

use super::VirtualIme;
use crate::core::Backend;

const STD_INPUT_HANDLE: u32 = 0xFFFF_FFF6; // (DWORD)-10
const STD_OUTPUT_HANDLE: u32 = 0xFFFF_FFF5; // (DWORD)-11

const ENABLE_PROCESSED_INPUT: u32 = 0x0001;
const ENABLE_LINE_INPUT: u32 = 0x0002;
const ENABLE_ECHO_INPUT: u32 = 0x0004;
const ENABLE_WINDOW_INPUT: u32 = 0x0008;
const ENABLE_QUICK_EDIT_MODE: u32 = 0x0040;
const ENABLE_EXTENDED_FLAGS: u32 = 0x0080;
const ENABLE_VIRTUAL_TERMINAL_PROCESSING: u32 = 0x0004;

const KEY_EVENT: u16 = 0x0001;
const WINDOW_BUFFER_SIZE_EVENT: u16 = 0x0004;

const RIGHT_ALT_PRESSED: u32 = 0x0001;
const LEFT_ALT_PRESSED: u32 = 0x0002;
const RIGHT_CTRL_PRESSED: u32 = 0x0004;
const LEFT_CTRL_PRESSED: u32 = 0x0008;

#[repr(C)]
#[derive(Clone, Copy)]
struct KeyEventRecord {
    b_key_down: i32,
    w_repeat_count: u16,
    w_virtual_key_code: u16,
    w_virtual_scan_code: u16,
    u_char: u16,
    dw_control_key_state: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct InputRecord {
    event_type: u16,
    _pad: u16,
    key_event: KeyEventRecord,
}

const _: () = {
    assert!(std::mem::size_of::<KeyEventRecord>() == 16);
    assert!(std::mem::size_of::<InputRecord>() == 20);
};

#[link(name = "kernel32")]
extern "system" {
    fn GetStdHandle(n_std_handle: u32) -> *mut c_void;
    fn GetConsoleMode(h_console_handle: *mut c_void, lp_mode: *mut u32) -> i32;
    fn SetConsoleMode(h_console_handle: *mut c_void, dw_mode: u32) -> i32;
    fn FlushConsoleInputBuffer(h_console_input: *mut c_void) -> i32;
    fn ReadConsoleInputW(
        h_console_input: *mut c_void,
        lp_buffer: *mut InputRecord,
        n_length: u32,
        lp_number_of_events_read: *mut u32,
    ) -> i32;
}

struct ConsoleGuard {
    in_handle: *mut c_void,
    out_handle: *mut c_void,
    old_in_mode: u32,
    old_out_mode: u32,
    restored: bool,
}

impl ConsoleGuard {
    fn enter() -> Result<Self, String> {
        unsafe {
            let in_handle = GetStdHandle(STD_INPUT_HANDLE);
            let out_handle = GetStdHandle(STD_OUTPUT_HANDLE);
            if in_handle.is_null()
                || in_handle as isize == -1
                || out_handle.is_null()
                || out_handle as isize == -1
            {
                return Err("无法获取控制台句柄".to_string());
            }

            let mut old_in_mode: u32 = 0;
            if GetConsoleMode(in_handle, &mut old_in_mode) == 0 {
                return Err(
                    "交互模式需要 Windows 控制台（请在 cmd、PowerShell 或 Windows Terminal 中运行）"
                        .to_string(),
                );
            }
            let mut old_out_mode: u32 = 0;
            if GetConsoleMode(out_handle, &mut old_out_mode) == 0 {
                return Err("无法读取控制台输出模式".to_string());
            }

            SetConsoleMode(
                out_handle,
                old_out_mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING,
            );

            let clear_mask = ENABLE_PROCESSED_INPUT
                | ENABLE_LINE_INPUT
                | ENABLE_ECHO_INPUT
                | ENABLE_QUICK_EDIT_MODE;
            let new_in_mode =
                (old_in_mode & !clear_mask) | ENABLE_WINDOW_INPUT | ENABLE_EXTENDED_FLAGS;
            if SetConsoleMode(in_handle, new_in_mode) == 0 {
                SetConsoleMode(out_handle, old_out_mode);
                return Err("无法切换控制台到逐键输入模式".to_string());
            }

            // 丢弃启动前已经排在控制台输入缓冲里的按键事件（启动命令的尾巴、
            // 编译等待时按下的键等），避免一启动就把 m 之类的字符带进缓冲。
            FlushConsoleInputBuffer(in_handle);

            let mut guard = Self {
                in_handle,
                out_handle,
                old_in_mode,
                old_out_mode,
                restored: false,
            };
            let mut stdout = io::stdout();
            if stdout
                .write_all(b"\x1b[?1049h\x1b[?25l\x1b[2J\x1b[H")
                .is_err()
                || stdout.flush().is_err()
            {
                guard.restore();
                return Err("无法进入交互界面".to_string());
            }
            Ok(guard)
        }
    }

    fn restore(&mut self) {
        if self.restored {
            return;
        }
        self.restored = true;
        unsafe {
            let mut stdout = io::stdout();
            let _ = stdout.write_all(b"\x1b[?25h\x1b[?1049l");
            let _ = stdout.flush();
            SetConsoleMode(self.in_handle, self.old_in_mode);
            SetConsoleMode(self.out_handle, self.old_out_mode);
        }
    }
}

impl Drop for ConsoleGuard {
    fn drop(&mut self) {
        self.restore();
    }
}

pub fn run(backend: &dyn Backend) -> Result<(), String> {
    let mut guard = ConsoleGuard::enter()?;
    let result = run_loop(backend, guard.in_handle);
    guard.restore();
    result
}

fn read_event(handle: *mut c_void) -> Result<InputRecord, String> {
    let mut record = InputRecord {
        event_type: 0,
        _pad: 0,
        key_event: KeyEventRecord {
            b_key_down: 0,
            w_repeat_count: 0,
            w_virtual_key_code: 0,
            w_virtual_scan_code: 0,
            u_char: 0,
            dw_control_key_state: 0,
        },
    };
    let mut read: u32 = 0;
    let ok = unsafe { ReadConsoleInputW(handle, &mut record, 1, &mut read) };
    if ok == 0 {
        return Err("读取控制台输入失败".to_string());
    }
    if read == 0 {
        return Err("控制台输入已结束".to_string());
    }
    Ok(record)
}

fn draw(ime: &VirtualIme, backend: &dyn Backend) -> Result<(), String> {
    let frame = ime.render(backend);
    let mut body = String::with_capacity(frame.len() + 8);
    for ch in frame.chars() {
        if ch == '\n' {
            body.push_str("\r\n");
        } else {
            body.push(ch);
        }
    }
    let mut stdout = io::stdout().lock();
    stdout
        .write_all(b"\x1b[H\x1b[2J")
        .map_err(|e| e.to_string())?;
    stdout
        .write_all(body.as_bytes())
        .map_err(|e| e.to_string())?;
    stdout.flush().map_err(|e| e.to_string())?;
    Ok(())
}

fn run_loop(backend: &dyn Backend, in_handle: *mut c_void) -> Result<(), String> {
    let mut ime = VirtualIme::new();
    draw(&ime, backend)?;

    loop {
        let record = read_event(in_handle)?;
        match record.event_type {
            WINDOW_BUFFER_SIZE_EVENT => {
                draw(&ime, backend)?;
                continue;
            }
            KEY_EVENT => {}
            _ => continue,
        }

        let key = record.key_event;
        if key.b_key_down == 0 {
            continue;
        }
        let code = key.u_char;
        // Ctrl+C：正常退出并恢复终端。
        if code == 0x03 {
            break;
        }
        let ctrl = key.dw_control_key_state & (LEFT_CTRL_PRESSED | RIGHT_CTRL_PRESSED) != 0;
        let alt = key.dw_control_key_state & (LEFT_ALT_PRESSED | RIGHT_ALT_PRESSED) != 0;
        if ctrl || alt {
            continue;
        }
        if code == 0 {
            // 方向键没有 Unicode 字符；对齐 Rime 默认的字符级左右移动。
            match key.w_virtual_key_code {
                0x25 => {
                    ime.move_left();
                }
                0x27 => {
                    ime.move_right();
                }
                _ => continue,
            }
            draw(&ime, backend)?;
            continue;
        }

        match code {
            0x1B => {
                ime.clear_buffer();
            }
            0x08 | 0x7F => {
                ime.backspace();
            }
            0x0D | 0x20 => {
                ime.select(backend, 0);
            }
            0x5B => {
                ime.prev_page();
            }
            0x5D => {
                ime.next_page(backend);
            }
            0x30 => {
                ime.select(backend, 9);
            }
            0x31..=0x39 => {
                ime.select(backend, (code - 0x31) as usize);
            }
            _ => match char::from_u32(code as u32) {
                Some(ch) if !ch.is_control() => ime.push_char(ch),
                _ => continue,
            },
        }
        draw(&ime, backend)?;
    }
    Ok(())
}
