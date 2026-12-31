# Developing Lago

## Layout

| File               | Role                                             |
|--------------------|--------------------------------------------------|
| `src/main.rs`      | Command line, project handling, linking          |
| `src/lexer.rs`     | Source text to tokens                            |
| `src/parser.rs`    | Tokens to syntax tree                            |
| `src/ast.rs`       | Syntax tree, types, size and layout helpers      |
| `src/check.rs`     | Type, move, borrow and exclusivity checking      |
| `src/codegen.rs`   | Cranelift IR and object file generation          |
| `src/runtime.c`    | Printing, panics, `String` and `Vec`             |

## Pipeline

```
source -> lexer -> parser -> check -> codegen -> program.o
                                                    + runtime.c -> cc -> executable
```

`runtime.c` is embedded in the compiler with `include_str!`, so rebuild the
compiler after editing it.

## Design notes

**Checker**
- Expression types are stored in `Expr::ty` and read by code generation.
- Move state is a set of variable ids, joined where control flow merges.
  Loops are repeated until the state stops changing.
- Variables bound by `match` borrow from the matched value, which stays frozen.
- Recursive types are allowed only through `Vec`.

**Code generation**
- All variables live in stack slots.
- Aggregates are passed by address and returned through a hidden pointer.
- `String` and `Vec` values are pointers to a heap header.
- Enums are an 8-byte tag followed by the payload.
- Symbols: `lago_main` for `main`, `lg_<name>` for functions,
  `lgdrop_N` for generated drop functions.

## Invariants

Breaking these causes leaks, double frees or memory corruption.

1. A moved place is zeroed. Runtime free functions ignore null.
2. Every owned value is registered in the `owned` stack of its scope.
3. Scope exit, `return`, `break` and `continue` drop exactly the scopes they leave.
4. Code generation assumes the checker accepted the program.

## Adding a feature

1. `lexer.rs`: new tokens, if any
2. `ast.rs`: new node or type
3. `parser.rs`: syntax
4. `check.rs`: typing and ownership rules, including rejection cases
5. `codegen.rs`: lowering, including drops
6. `runtime.c` and the `RUNTIME` table, if a runtime function is needed
7. Tests and `README.md`

## Testing

There is no automated test suite yet. Test manually:

```sh
cargo build --release
./target/release/lago build heap.lago
valgrind --leak-check=full ./heap
```

For ownership changes, test early `return`, `break`, `continue`, reassignment
and moves inside `if`. Also write programs that **must** be rejected.

## Roadmap (proposed)

1. Error messages with columns and source lines
2. Test suite with accepted and rejected programs
3. Further language features, one step at a time

## Conventions

- Run `cargo fmt` and `cargo clippy` before committing.
- Source files should start with `// SPDX-License-Identifier: GPL-3.0-or-later`.
- Contributions are accepted under GPL-3.0-or-later.
