mod ast;
mod check;
mod codegen;
mod lexer;
mod parser;

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};
use std::{env, fs};

const HELP: &str = "\
Lago compiler

Usage:
  lago new <name>       create a new project
  lago build [file]     compile a project or a single file
  lago run [file]       compile and run
  lago check [file]     check for errors only
  lago clean            delete the build directory
  lago version          show the version
  lago help             show this help";

/// A temporary directory that is deleted when dropped.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Result<TempDir, String> {
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|e| e.to_string())?
            .as_nanos();
        let path = env::temp_dir().join(format!("lago-{}-{time}", std::process::id()));
        // `create_dir` fails if the path already exists.
        fs::create_dir(&path).map_err(|e| format!("cannot create temp directory: {e}"))?;
        Ok(TempDir(path))
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Target {
    source: PathBuf,
    output: PathBuf,
}

/// Lex, parse and check a source file.
fn front_end(source: &Path) -> Result<ast::Program, String> {
    let name = source.display();
    let at = |e: String| format!("{name}: {e}");
    let text = fs::read_to_string(source).map_err(|e| at(e.to_string()))?;
    let tokens = lexer::lex(&text).map_err(at)?;
    let program = parser::parse(tokens).map_err(at)?;
    check::check(&program).map_err(at)?;
    Ok(program)
}

fn compile(source: &Path, output: &Path) -> Result<(), String> {
    let program = front_end(source)?;
    let object = codegen::compile(&program)?;

    let tmp = TempDir::new()?;
    let obj = tmp.0.join("program.o");
    let runtime = tmp.0.join("runtime.c");
    fs::write(&obj, object).map_err(|e| e.to_string())?;
    fs::write(&runtime, include_str!("runtime.c")).map_err(|e| e.to_string())?;

    let status = Command::new("cc")
        .arg(&obj)
        .arg(&runtime)
        .arg("-o")
        .arg(output)
        .status()
        .map_err(|e| format!("cannot run `cc` (is GCC installed?): {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err("linking failed".into())
    }
}

fn execute(program: &Path) -> Result<i32, String> {
    let status = Command::new(program)
        .status()
        .map_err(|e| format!("cannot run program: {e}"))?;
    status
        .code()
        .ok_or_else(|| "program was terminated by a signal".to_string())
}

/// Look for `Lago.toml` here or in a parent directory.
fn find_root() -> Result<PathBuf, String> {
    let mut dir = env::current_dir().map_err(|e| e.to_string())?;
    loop {
        if dir.join("Lago.toml").is_file() {
            return Ok(dir);
        }
        if !dir.pop() {
            return Err("no Lago.toml found; give a file or run `lago new <name>`".into());
        }
    }
}

fn valid_name(name: &str) -> Result<(), String> {
    let starts_well = name.starts_with(|c: char| c.is_ascii_alphabetic());
    let all_good = name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    if starts_well && all_good {
        Ok(())
    } else {
        Err(format!("invalid project name `{name}`"))
    }
}

/// Read `name` from the `[package]` section.
fn package_name(manifest: &Path) -> Result<String, String> {
    let text = fs::read_to_string(manifest).map_err(|e| e.to_string())?;
    let mut in_package = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            in_package = line == "[package]";
        } else if let Some((key, value)) = line.split_once('=') {
            if in_package && key.trim() == "name" {
                let name = value.trim().trim_matches('"');
                valid_name(name)?;
                return Ok(name.to_string());
            }
        }
    }
    Err("Lago.toml has no package name".into())
}

/// Work out what to compile: a single file or the current project.
fn target(file: Option<&str>) -> Result<Target, String> {
    if let Some(file) = file {
        let source = PathBuf::from(file);
        if source.extension() != Some(OsStr::new("lago")) {
            return Err(format!("`{file}` is not a .lago file"));
        }
        let stem = source.file_stem().ok_or("bad file name")?;
        let output = Path::new(".").join(stem);
        Ok(Target { source, output })
    } else {
        let root = find_root()?;
        let name = package_name(&root.join("Lago.toml"))?;
        Ok(Target {
            source: root.join("src/main.lago"),
            output: root.join("build").join(name),
        })
    }
}

fn build(t: &Target) -> Result<(), String> {
    if let Some(dir) = t.output.parent() {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    compile(&t.source, &t.output)
}

fn new_project(name: &str) -> Result<(), String> {
    valid_name(name)?;
    let root = Path::new(name);
    // Never overwrite an existing directory.
    fs::create_dir(root).map_err(|e| format!("cannot create `{name}`: {e}"))?;
    fs::create_dir(root.join("src")).map_err(|e| e.to_string())?;

    let manifest = format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n");
    let main = "fc main() {\n    print(\"Saluton, mondo!\");\n}\n";
    for (path, text) in [
        ("Lago.toml", manifest.as_str()),
        ("src/main.lago", main),
        (".gitignore", "/build\n"),
    ] {
        fs::write(root.join(path), text).map_err(|e| e.to_string())?;
    }
    println!("Created project `{name}`");
    Ok(())
}

fn drive() -> Result<i32, String> {
    let args: Vec<String> = env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();

    match args.as_slice() {
        [] | ["help" | "--help" | "-h"] => println!("{HELP}"),
        ["version" | "--version" | "-V"] => println!("lago {}", env!("CARGO_PKG_VERSION")),
        ["new", name] => new_project(name)?,
        ["check", rest @ ..] if rest.len() <= 1 => {
            front_end(&target(rest.first().copied())?.source)?;
            println!("No errors found");
        }
        ["build", rest @ ..] if rest.len() <= 1 => {
            let t = target(rest.first().copied())?;
            build(&t)?;
            println!("Built {}", t.output.display());
        }
        ["run"] => {
            let t = target(None)?;
            build(&t)?;
            return execute(&t.output);
        }
        ["run", file] => {
            // Running a single file leaves no binary behind.
            let tmp = TempDir::new()?;
            let mut t = target(Some(*file))?;
            t.output = tmp.0.join("program");
            build(&t)?;
            return execute(&t.output);
        }
        ["clean"] => {
            let dir = find_root()?.join("build");
            if dir.exists() {
                fs::remove_dir_all(dir).map_err(|e| e.to_string())?;
            }
        }
        _ => return Err("unknown command; try `lago help`".into()),
    }
    Ok(0)
}

fn main() {
    match drive() {
        Ok(code) => std::process::exit(code),
        Err(e) => {
            eprintln!("error: {e}");
            std::process::exit(1);
        }
    }
}
