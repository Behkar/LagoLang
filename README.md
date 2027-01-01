# Lago Lang

<p align="center">
  <img src="assets/logo.png" alt="logo LagoLang" width="400">
</p>

<h1 align="center">Lago Programming Language</h1>

<hr style="border: none; border-top: 1px solid #30363d; margin: 12px 0;" />

<p align="center">
  Lago is a small, statically typed, compiled language with ownership and <strong>no lifetime annotations</strong>. Its compiler is written in Rust and uses.
</p>

<p align="center">
  <img src="https://img.shields.io/badge/Lago-Programming%20Language-5865F2?style=for-the-badge&logo=github&logoColor=white" alt="Lago">
  <img src="https://img.shields.io/badge/RELEASE-v1.0.0-0078d4?style=for-the-badge" alt="Release">
  <img src="https://img.shields.io/github/repo-size/Behkar/LagoLang?style=for-the-badge&label=REPO%20SIZE" alt="Repo Size">
</p>

<p align="center">
  <img src="https://img.shields.io/badge/LINUX-All%20Distros-FCC624?style=for-the-badge&logo=linux&logoColor=black" alt="Linux">
  <img src="https://img.shields.io/badge/OS-Linux%20%2F%20Unix-2ea44f?style=for-the-badge" alt="OS">
</p>

[Cranelift](https://cranelift.dev) to generate native code. The name is inspired by Esperanto.

> **Status:** early experimental project. The language and the compiler may change
> without notice. The latest features (`String`, `Vec`, tuples, automatic drops)
> have not yet been verified by a build and test run. Do not use it in production.

## Example

```
fc add_all(borrow v: Vec<i64>) -> i64 {
    let mut total = 0;
    for i in 0..v.len() {
        total += v[i];
    }
    return total;
}

fc main() {
    let mut v: Vec<i64> = Vec::new();
    v.push(40);
    v.push(2);
    print(add_all(borrow v));
}
```

## Installation

### Requirements

- Linux (x86_64 is the primary target; aarch64 is intended but untested)
- A recent stable Rust toolchain with Cargo, to build the compiler
- A C compiler available as `cc`, to build the runtime and link programs

### Build and install

```sh
git clone https://github.com/Behkar/LagoLang.git
cd LagoLang
sh install.sh
```

This installs `lago` to `~/.local/bin`. Make sure that directory is in your `PATH`:

```sh
export PATH="$HOME/.local/bin:$PATH"
```

Cargo is only needed to build the compiler. Writing Lago programs requires only
`lago` and `cc`.

## Usage

```sh
lago new hello     # create a project
cd hello
lago run           # build and run
```

| Command             | Description                        |
|---------------------|------------------------------------|
| `lago new <name>`   | Create a new project               |
| `lago build [file]` | Compile a project or a single file |
| `lago run [file]`   | Compile and run                    |
| `lago check [file]` | Check for errors without building  |
| `lago clean`        | Remove build output                |
| `lago version`      | Show the version                   |
| `lago help`         | Show help                          |

## Supported features

**Types**
- Integers: `i8` `i16` `i32` `i64` `u8` `u16` `u32` `u64` `isize` `usize`
- Floating point: `f32` `f64`
- `bool`, `char`, `str`, growable `String` and `Vec<T>`
- Fixed arrays `[T; N]`, tuples, structs, enums with data
- Explicit conversion with `as` (no implicit conversion)

**Statements and control flow**
- `let`, `let mut`, tuple destructuring
- Assignment and compound assignment, including bit operators
- `if` / `else if`, `while`, `for i in a..b`, `break`, `continue`, `return`
- `match` on enum variants (exhaustive), integers and characters
  (alternatives `1 | 2`, ranges `3..10` with the end excluded)
- `loop` (infinite loop, left with `break` or `return`)
- `until condition` (repeats while the condition is false)

**Ownership**
- Passing by value moves non-`Copy` values
- `borrow` and `inout` parameter modes, written at both declaration and call site
- Exclusivity checking for borrowed and `inout` arguments
- Automatic release of heap memory when the owner goes out of scope

**Built-ins**
- `print`, `len`
- `String::new`, `String::from`, `push`, `push_str`
- `Vec::new` (needs a type annotation), `push`, `pop`, `len`
- `clone` for `String` and for `Vec` with non-heap elements

**Runtime checks**
Integer overflow, division by zero, out-of-bounds access, oversized shifts and
popping an empty `Vec` stop the program with a line number and exit code 101.

## Unsupported features

Not available by design:
- Lifetime annotations

Not implemented:
- User-defined generics, traits, methods
- Closures and function values
- Modules, imports, multiple source files, external packages
- Returning or storing references
- Slices, hash maps and other collections
- Moving a value out of a field or element
- Reading input, file access, command-line arguments, networking
- Calling C functions from Lago
- Threads and async
- SIMD
- Debug information
- Platforms other than Linux

## Limitations

- The compiler stops at the first error and reports only a line number.
- Every scalar occupies 8 bytes in memory, so small integer types save no space.
- Arrays are limited to 8192 elements, and there is a 65536-byte size limit on values.
- No performance measurements have been made.

## Contributing

See [DEVELOPMENT.md](DEVELOPMENT.md).

## License

Copyright (C) 2025 Mahdi Behkar

This program is free software: you can redistribute it and/or modify it under the
terms of the GNU General Public License as published by the Free Software
Foundation, either version 3 of the License, or (at your option) any later version.

This program is distributed in the hope that it will be useful, but WITHOUT ANY
WARRANTY; without even the implied warranty of MERCHANTABILITY or FITNESS FOR A
PARTICULAR PURPOSE. See the [LICENSE](LICENSE) file for details.
