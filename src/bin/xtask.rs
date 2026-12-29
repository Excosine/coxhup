//! Repository build/package tasks, available through `cargo xtask`.

use std::env;
use std::fs;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::{self, Command};

const SCHEMA_TEMPLATE: &str = "rime-integration/schema/coxhup.schema.yaml.in";
const PACKAGE_README: &str = r#"# coxhup Rime package

This directory is a Rime user data directory containing the coxhup schema,
Rust decoder, Lua bridge, data files, and optional octagram language model.

Install:

1. Close Weasel.
2. Point Weasel's RimeUserDir at this directory, or copy its contents into
   %AppData%\Rime (merge default.custom.yaml if you already have one).
3. Run WeaselDeployer.exe /deploy.
4. Select the coxhup schema and type, for example, ni / qrli / yiqinuli.

The schema uses paths relative to this user directory; move the directory as
a whole. `data/lm.gram` is optional; without it, multiword candidates are
hidden and coxhup logs a warning. The included weasel.custom.yaml switches
the candidate window to a horizontal Fluent light skin and enables inline
preedit so input is shown in the target application.

In the candidate window, highlight a coxhup candidate with Tab or the arrow
keys, then press Ctrl+Shift+Delete to delete that candidate's user words and
selection count and refresh the list. Ctrl+Alt+Delete is reserved by Windows.

The package also contains `user_memory.exe` for inspecting or repairing the
Rust user memory:

  user_memory.exe user_memory.tsv list
  user_memory.exe user_memory.tsv remove-count <text>
  user_memory.exe user_memory.tsv remove-word <text>
  user_memory.exe user_memory.tsv reset

Stop WeaselServer before modifying memory from the command line.

Install with:

  .\Install-RimePackage.ps1 -RimeUserDir "$env:APPDATA\Rime"

The installer backs up conflicting default/weasel customization files.
"#;

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("package") => run_package(&args[1..]),
        Some("schema") => run_schema(&args[1..]),
        Some("help") | Some("-h") | Some("--help") | None => {
            print_help();
            Ok(())
        }
        Some(other) => Err(format!(
            "unknown command `{other}`; run `cargo xtask --help`"
        )),
    };
    if let Err(error) = result {
        eprintln!("cargo xtask: {error}");
        process::exit(1);
    }
}

fn print_help() {
    println!(
        "Usage:
  cargo xtask package [--debug] [--skip-lexicon] [--bridge PATH] [--lm PATH] [--out-dir PATH]
  cargo xtask schema [--check]

`package` builds the release runtime and utility only, rebuilds lexicon.bin,
finds or builds coxhup_bridge.dll, renders the Rime schema, stages the package,
and creates the zip. It does not run tests by default.
With `--debug`, it uses the debug profile, runs tests, and builds all debug
tools before packaging. `schema` renders the development schema from the
single template."
    );
}

#[derive(Debug)]
struct PackageOptions {
    debug: bool,
    skip_lexicon: bool,
    bridge: Option<PathBuf>,
    lm: Option<PathBuf>,
    out_dir: Option<PathBuf>,
}

struct SchemaPaths {
    bridge: String,
    rust_dll: String,
    data_dir: String,
    user_memory: String,
}

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn run_package(args: &[String]) -> Result<(), String> {
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        print_help();
        return Ok(());
    }
    let options = parse_package_options(args)?;
    let repo = repo_root();

    if options.debug {
        // Debug mode is the only mode that builds/runs the test harness and all
        // development/test binaries.
        run_cargo(&repo, &["test"])?;
        run_cargo(&repo, &["build"])?;
    } else {
        // Release packaging deliberately builds only the runtime library and
        // the shipped utility; tests and dev-only tools are not compiled.
        run_cargo(
            &repo,
            &["build", "--release", "--lib", "--bin", "user_memory"],
        )?;
    }

    if !options.skip_lexicon {
        if options.debug {
            run_cargo(&repo, &["run", "--bin", "build_lexicon"])?;
        } else {
            run_cargo(&repo, &["run", "--release", "--bin", "build_lexicon"])?;
        }
    }

    let bridge = find_or_build_bridge(&repo, options.bridge.as_deref())?;
    write_dev_schema(&repo)?;

    let out_root = match options.out_dir.as_deref() {
        Some(path) if path.is_absolute() => path.to_path_buf(),
        Some(path) => repo.join(path),
        None if options.debug => repo.join("target/rime-user-package-debug"),
        None => repo.join("target/rime-user-package"),
    };
    let user_dir = out_root.join("rime-user");
    let zip = out_root.join("rime-user.zip");
    if user_dir.exists() {
        fs::remove_dir_all(&user_dir)
            .map_err(|error| format!("remove old package {}: {error}", user_dir.display()))?;
    }
    fs::create_dir_all(user_dir.join("lua"))
        .map_err(|error| format!("create package lua directory: {error}"))?;
    fs::create_dir_all(user_dir.join("data"))
        .map_err(|error| format!("create package data directory: {error}"))?;

    let artifact_dir = repo.join(if options.debug {
        "target/debug"
    } else {
        "target/release"
    });
    let rust_dll = artifact_dir.join(if cfg!(windows) {
        "coxhup.dll"
    } else {
        "libcoxhup.so"
    });
    let memory_exe = artifact_dir.join(if cfg!(windows) {
        "user_memory.exe"
    } else {
        "user_memory"
    });
    require_file(&rust_dll)?;
    require_file(&memory_exe)?;

    copy_file(
        &repo.join("rime-user/default.custom.yaml"),
        &user_dir.join("default.custom.yaml"),
    )?;
    copy_file(
        &repo.join("rime-user/weasel.custom.yaml"),
        &user_dir.join("weasel.custom.yaml"),
    )?;
    copy_file(&repo.join("rime-user/rime.lua"), &user_dir.join("rime.lua"))?;
    copy_file(
        &repo.join("rime-integration/tools/Install-RimePackage.ps1"),
        &user_dir.join("Install-RimePackage.ps1"),
    )?;
    copy_file(
        &repo.join("rime-user/lua/coxhup.lua"),
        &user_dir.join("lua/coxhup.lua"),
    )?;
    copy_file(&rust_dll, &user_dir.join("lua/coxhup.dll"))?;
    copy_file(&bridge, &user_dir.join("lua/coxhup_bridge.dll"))?;
    copy_file(&memory_exe, &user_dir.join("user_memory.exe"))?;

    for name in ["base_table.tsv", "char_freq.tsv", "lexicon.bin"] {
        copy_file(
            &repo.join("data").join(name),
            &user_dir.join("data").join(name),
        )?;
    }
    let lm_source = options
        .lm
        .as_deref()
        .map(|path| resolve_path(&repo, path))
        .unwrap_or_else(|| repo.join("data/lm.gram"));
    if lm_source.exists() {
        copy_file(&lm_source, &user_dir.join("data/lm.gram"))?;
    } else if options.lm.is_some() {
        return Err(format!("LM model not found: {}", lm_source.display()));
    }

    let package_schema = render_schema(
        &repo,
        &SchemaPaths {
            bridge: "lua/coxhup_bridge.dll".to_string(),
            rust_dll: "lua/coxhup.dll".to_string(),
            data_dir: "data".to_string(),
            user_memory: "user_memory.tsv".to_string(),
        },
    )?;
    fs::write(user_dir.join("coxhup.schema.yaml"), package_schema)
        .map_err(|error| format!("write package schema: {error}"))?;
    fs::write(user_dir.join("README.md"), PACKAGE_README)
        .map_err(|error| format!("write package README: {error}"))?;

    zip_directory(&user_dir, &zip)?;
    println!("package ready: {}", user_dir.display());
    println!("zip: {}", zip.display());
    Ok(())
}

fn run_schema(args: &[String]) -> Result<(), String> {
    let check = match args {
        [] => false,
        [flag] if flag == "--check" => true,
        _ => return Err("usage: cargo xtask schema [--check]".to_string()),
    };
    let repo = repo_root();
    let rendered = render_dev_schema(&repo)?;
    let path = repo.join("rime-user/coxhup.schema.yaml");
    if check {
        let current = fs::read_to_string(&path)
            .map_err(|error| format!("read generated schema {}: {error}", path.display()))?;
        if current != rendered {
            return Err(format!(
                "{} is out of date; run `cargo xtask schema`",
                path.display()
            ));
        }
        println!("schema is up to date: {}", path.display());
    } else {
        fs::write(&path, rendered).map_err(|error| format!("write {}: {error}", path.display()))?;
        println!("schema ready: {}", path.display());
    }
    Ok(())
}

fn write_dev_schema(repo: &Path) -> Result<(), String> {
    let rendered = render_dev_schema(repo)?;
    let path = repo.join("rime-user/coxhup.schema.yaml");
    fs::write(&path, rendered).map_err(|error| format!("write {}: {error}", path.display()))?;
    Ok(())
}

fn render_dev_schema(repo: &Path) -> Result<String, String> {
    let root = repo.to_string_lossy().replace('\\', "/");
    render_schema(
        repo,
        &SchemaPaths {
            bridge: format!("{root}/rime-user/lua/coxhup_bridge.dll"),
            rust_dll: format!("{root}/rime-user/lua/coxhup.dll"),
            data_dir: format!("{root}/data"),
            user_memory: format!("{root}/rime-user/user_memory.tsv"),
        },
    )
}

fn render_schema(repo: &Path, values: &SchemaPaths) -> Result<String, String> {
    let path = repo.join(SCHEMA_TEMPLATE);
    let template = fs::read_to_string(&path)
        .map_err(|error| format!("read schema template {}: {error}", path.display()))?;
    let mut rendered = template;
    for (token, value) in [
        ("@BRIDGE@", &values.bridge),
        ("@RUST_DLL@", &values.rust_dll),
        ("@DATA_DIR@", &values.data_dir),
        ("@USER_MEMORY@", &values.user_memory),
    ] {
        if !rendered.contains(token) {
            return Err(format!(
                "schema template {} is missing {token}",
                path.display()
            ));
        }
        rendered = rendered.replace(token, value);
    }
    for token in ["@BRIDGE@", "@RUST_DLL@", "@DATA_DIR@", "@USER_MEMORY@"] {
        if rendered.contains(token) {
            return Err(format!(
                "schema template {} still contains {token}",
                path.display()
            ));
        }
    }
    Ok(rendered)
}

fn parse_package_options(args: &[String]) -> Result<PackageOptions, String> {
    let mut options = PackageOptions {
        debug: false,
        skip_lexicon: false,
        bridge: None,
        lm: None,
        out_dir: None,
    };
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--debug" => options.debug = true,
            "--skip-lexicon" => options.skip_lexicon = true,
            "--help" | "-h" => {
                print_help();
                return Ok(options);
            }
            "--bridge" | "--lm" | "--out-dir" => {
                let flag = args[index].as_str();
                index += 1;
                let value = args
                    .get(index)
                    .ok_or_else(|| format!("{flag} requires a value"))?;
                match flag {
                    "--bridge" => options.bridge = Some(PathBuf::from(value)),
                    "--lm" => options.lm = Some(PathBuf::from(value)),
                    "--out-dir" => options.out_dir = Some(PathBuf::from(value)),
                    _ => unreachable!(),
                }
            }
            other => return Err(format!("unknown package option `{other}`")),
        }
        index += 1;
    }
    Ok(options)
}

fn run_cargo(repo: &Path, args: &[&str]) -> Result<(), String> {
    let temp = repo.join("target/cargo-tmp");
    fs::create_dir_all(&temp).map_err(|error| format!("create cargo temp directory: {error}"))?;
    let mut command = Command::new("cargo");
    command
        .args(args)
        .current_dir(repo)
        .env("TEMP", &temp)
        .env("TMP", &temp);
    println!("==> cargo {}", args.join(" "));
    let status = command
        .status()
        .map_err(|error| format!("failed to run cargo {}: {error}", args.join(" ")))?;
    if !status.success() {
        return Err(format!("cargo {} failed with {status}", args.join(" ")));
    }
    Ok(())
}

fn find_or_build_bridge(repo: &Path, explicit: Option<&Path>) -> Result<PathBuf, String> {
    let mut candidates = Vec::new();
    if let Some(path) = explicit {
        candidates.push(resolve_path(repo, path));
    }
    candidates.push(repo.join("target/coxhup_bridge.dll"));
    if let Ok(appdata) = env::var("APPDATA") {
        candidates.push(PathBuf::from(appdata).join("Rime/lua/coxhup_bridge.dll"));
    }
    candidates.push(repo.join("rime-user/lua/coxhup_bridge.dll"));

    if let Some(found) = candidates.into_iter().find(|path| path.exists()) {
        let target = repo.join("target/coxhup_bridge.dll");
        if found != target {
            copy_file(&found, &target)?;
        }
        return Ok(target);
    }

    build_bridge(repo)?;
    let target = repo.join("target/coxhup_bridge.dll");
    if target.exists() {
        Ok(target)
    } else {
        Err("bridge build did not produce target/coxhup_bridge.dll".to_string())
    }
}

fn build_bridge(repo: &Path) -> Result<(), String> {
    let lua_headers = repo.join("upstream/lua");
    let lua_lib = repo.join("target/rime_lua.lib");
    if !lua_headers.is_dir() || !lua_lib.is_file() {
        return Err(format!(
            "找不到 coxhup_bridge.dll。请用 --bridge 指定，或准备 {} 和 {} 后重试",
            lua_headers.display(),
            lua_lib.display()
        ));
    }
    let vswhere = env::var("ProgramFiles(x86)")
        .ok()
        .map(|root| PathBuf::from(root).join("Microsoft Visual Studio/Installer/vswhere.exe"))
        .filter(|path| path.exists())
        .ok_or_else(|| "找不到 vswhere.exe，无法定位 Visual Studio".to_string())?;
    let output = Command::new(&vswhere)
        .args(["-latest", "-products", "*", "-property", "installationPath"])
        .output()
        .map_err(|error| format!("run vswhere: {error}"))?;
    if !output.status.success() {
        return Err("vswhere failed to locate Visual Studio".to_string());
    }
    let install = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let vcvars = Path::new(&install).join("VC/Auxiliary/Build/vcvars64.bat");
    if !vcvars.is_file() {
        return Err(format!("找不到 vcvars64.bat: {}", vcvars.display()));
    }
    let source = repo.join("rime-integration/lua/coxhup_bridge.cc");
    let include = repo.join("rime-integration/include");
    let target = repo.join("target/coxhup_bridge.dll");
    let command = format!(
        "call \"{}\" >nul && cl /nologo /std:c++17 /EHsc /utf-8 /LD /I \"{}\" /I \"{}\" \"{}\" /Fe:\"{}\" /link \"{}\"",
        vcvars.display(),
        lua_headers.display(),
        include.display(),
        source.display(),
        target.display(),
        lua_lib.display()
    );
    println!("==> build Lua bridge");
    let status = Command::new("cmd")
        .args(["/c", &command])
        .current_dir(repo)
        .status()
        .map_err(|error| format!("run MSVC bridge build: {error}"))?;
    if !status.success() {
        return Err(format!("Lua bridge build failed with {status}"));
    }
    Ok(())
}

fn zip_directory(user_dir: &Path, zip: &Path) -> Result<(), String> {
    if zip.exists() {
        fs::remove_file(zip)
            .map_err(|error| format!("remove old zip {}: {error}", zip.display()))?;
    }
    let mut files = Vec::new();
    collect_zip_files(user_dir, user_dir, &mut files)?;
    files.sort_by(|a, b| a.1.cmp(&b.1));

    let file =
        fs::File::create(zip).map_err(|error| format!("create zip {}: {error}", zip.display()))?;
    let mut out = BufWriter::new(file);
    let mut central = Vec::new();
    let mut offset = 0u64;
    const DOS_DATE: u16 = 0x0021; // 1980-01-01
    const DOS_TIME: u16 = 0;
    const FLAGS: u16 = 0x0800; // UTF-8 names

    for (path, name) in files {
        let data = fs::read(&path)
            .map_err(|error| format!("read package file {}: {error}", path.display()))?;
        let name_bytes = name.as_bytes();
        let name_len =
            u16::try_from(name_bytes.len()).map_err(|_| format!("zip path too long: {name}"))?;
        let size =
            u32::try_from(data.len()).map_err(|_| format!("file too large for zip: {name}"))?;
        let crc = crc32(&data);

        write_u32(&mut out, 0x0403_4b50)?;
        write_u16(&mut out, 20)?;
        write_u16(&mut out, FLAGS)?;
        write_u16(&mut out, 0)?;
        write_u16(&mut out, DOS_TIME)?;
        write_u16(&mut out, DOS_DATE)?;
        write_u32(&mut out, crc)?;
        write_u32(&mut out, size)?;
        write_u32(&mut out, size)?;
        write_u16(&mut out, name_len)?;
        write_u16(&mut out, 0)?;
        out.write_all(name_bytes)
            .map_err(|error| format!("write zip entry name: {error}"))?;
        out.write_all(&data)
            .map_err(|error| format!("write zip entry data: {error}"))?;

        central.push(CentralZipEntry {
            name: name_bytes.to_vec(),
            crc,
            size,
            offset: u32::try_from(offset).map_err(|_| "zip offset exceeds 4 GiB".to_string())?,
        });
        offset = offset
            .checked_add(30 + name_bytes.len() as u64 + data.len() as u64)
            .ok_or_else(|| "zip offset overflow".to_string())?;
    }

    let central_offset = offset;
    for entry in &central {
        let name_len =
            u16::try_from(entry.name.len()).map_err(|_| "zip central name too long".to_string())?;
        write_u32(&mut out, 0x0201_4b50)?;
        write_u16(&mut out, 20)?;
        write_u16(&mut out, 20)?;
        write_u16(&mut out, FLAGS)?;
        write_u16(&mut out, 0)?;
        write_u16(&mut out, DOS_TIME)?;
        write_u16(&mut out, DOS_DATE)?;
        write_u32(&mut out, entry.crc)?;
        write_u32(&mut out, entry.size)?;
        write_u32(&mut out, entry.size)?;
        write_u16(&mut out, name_len)?;
        write_u16(&mut out, 0)?;
        write_u16(&mut out, 0)?;
        write_u16(&mut out, 0)?;
        write_u16(&mut out, 0)?;
        write_u32(&mut out, 0)?;
        write_u32(&mut out, entry.offset)?;
        out.write_all(&entry.name)
            .map_err(|error| format!("write central directory name: {error}"))?;
        offset = offset
            .checked_add(46 + entry.name.len() as u64)
            .ok_or_else(|| "zip central directory offset overflow".to_string())?;
    }

    let central_size = offset - central_offset;
    let count = u16::try_from(central.len())
        .map_err(|_| "too many files for this zip writer".to_string())?;
    write_u32(&mut out, 0x0605_4b50)?;
    write_u16(&mut out, 0)?;
    write_u16(&mut out, 0)?;
    write_u16(&mut out, count)?;
    write_u16(&mut out, count)?;
    write_u32(
        &mut out,
        u32::try_from(central_size).map_err(|_| "central directory too large".to_string())?,
    )?;
    write_u32(
        &mut out,
        u32::try_from(central_offset)
            .map_err(|_| "central directory offset too large".to_string())?,
    )?;
    write_u16(&mut out, 0)?;
    out.flush()
        .map_err(|error| format!("flush zip {}: {error}", zip.display()))?;
    Ok(())
}

struct CentralZipEntry {
    name: Vec<u8>,
    crc: u32,
    size: u32,
    offset: u32,
}

fn collect_zip_files(
    root: &Path,
    dir: &Path,
    out: &mut Vec<(PathBuf, String)>,
) -> Result<(), String> {
    let mut entries = Vec::new();
    for entry in fs::read_dir(dir)
        .map_err(|error| format!("read package directory {}: {error}", dir.display()))?
    {
        entries.push(
            entry
                .map_err(|error| format!("read package directory entry: {error}"))?
                .path(),
        );
    }
    entries.sort();
    for path in entries {
        if path.is_dir() {
            collect_zip_files(root, &path, out)?;
        } else if path.is_file() {
            let relative = path
                .strip_prefix(root)
                .map_err(|_| format!("path outside package: {}", path.display()))?;
            let name = relative.to_string_lossy().replace('\\', "/");
            out.push((path, name));
        }
    }
    Ok(())
}

fn write_u16(out: &mut impl Write, value: u16) -> Result<(), String> {
    out.write_all(&value.to_le_bytes())
        .map_err(|error| format!("write zip: {error}"))
}

fn write_u32(out: &mut impl Write, value: u32) -> Result<(), String> {
    out.write_all(&value.to_le_bytes())
        .map_err(|error| format!("write zip: {error}"))
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for byte in data {
        crc ^= *byte as u32;
        for _ in 0..8 {
            if crc & 1 != 0 {
                crc = (crc >> 1) ^ 0xedb8_8320;
            } else {
                crc >>= 1;
            }
        }
    }
    !crc
}

fn resolve_path(repo: &Path, path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        repo.join(path)
    }
}

fn require_file(path: &Path) -> Result<(), String> {
    if path.is_file() {
        Ok(())
    } else {
        Err(format!("missing required file {}", path.display()))
    }
}

fn copy_file(source: &Path, destination: &Path) -> Result<(), String> {
    if !source.is_file() {
        return Err(format!("missing package input {}", source.display()));
    }
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("create {}: {error}", parent.display()))?;
    }
    fs::copy(source, destination).map_err(|error| {
        format!(
            "copy {} -> {}: {error}",
            source.display(),
            destination.display()
        )
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn package_defaults_to_release_and_debug_flag_switches_profile() {
        let release = parse_package_options(&[]).unwrap();
        assert!(!release.debug);
        assert!(release.out_dir.is_none());
        let debug = parse_package_options(&["--debug".to_string()]).unwrap();
        assert!(debug.debug);
    }

    #[test]
    fn renders_all_schema_placeholders() {
        let repo = repo_root();
        let rendered = render_schema(
            &repo,
            &SchemaPaths {
                bridge: "BRIDGE".to_string(),
                rust_dll: "RUST".to_string(),
                data_dir: "DATA".to_string(),
                user_memory: "MEMORY".to_string(),
            },
        )
        .unwrap();
        assert!(rendered.contains("bridge: BRIDGE"));
        assert!(rendered.contains("rust_dll: RUST"));
        assert!(rendered.contains("data_dir: DATA"));
        assert!(rendered.contains("user_memory: MEMORY"));
    }
}
