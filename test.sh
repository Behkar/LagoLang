#!/bin/sh
mkdir -p tests/ok tests/bad && cd tests || exit 1

cat > ok/exits.lago <<'EOF'
// expect: 7 3
fc early(n: i64) -> i64 {
    let s = String::from("early");
    if n > 0 { return 7; }
    return 3;
}
fc main() {
    print(early(1));
    print(early(0));
    for i in 0..5 {
        let s = String::from("x");
        if i == 1 { continue; }
        if i == 3 { break; }
    }
}
EOF

cat > ok/reassign.lago <<'EOF'
// expect: two three
fc main() {
    let mut s = String::from("one");
    s = String::from("two");
    print(s);
    for i in 0..3 { s = String::from("three"); }
    print(s);
}
EOF

cat > ok/branch.lago <<'EOF'
// expect: a b
fc take(s: String) { print(s); }
fc run(flag: bool) {
    let s = String::from("a");
    if flag { take(s); }
}
fc main() {
    run(true);
    run(false);
    print("b");
}
EOF

cat > ok/nested.lago <<'EOF'
// expect: bag 1 pair full
struct Bag { name: String, items: Vec<String> }
enum Msg { Text(String), Empty }
fc main() {
    let mut items: Vec<String> = Vec::new();
    items.push(String::from("x"));
    let b = Bag { name: String::from("bag"), items: items };
    print(b.name);
    print(b.items.len());
    let t = (String::from("pair"), 2);
    print(t.0);
    let m = Msg::Text(String::from("full"));
    match m {
        Msg::Text(s) => { print(s); }
        Msg::Empty => {}
    }
    let e = Msg::Empty;
}
EOF

cat > bad/use_after_move.lago <<'EOF'
fc take(s: String) {}
fc main() { let s = String::from("a"); take(s); print(s); }
EOF

cat > bad/maybe_moved.lago <<'EOF'
fc take(s: String) {}
fc main() { let s = String::from("a"); if true { take(s); } print(s); }
EOF

cat > bad/moved_in_loop.lago <<'EOF'
fc take(s: String) {}
fc main() { let s = String::from("a"); for i in 0..2 { take(s); } }
EOF

cat > bad/alias.lago <<'EOF'
fc f(inout a: String, borrow b: String) {}
fc main() { let mut s = String::from("a"); f(inout s, borrow s); }
EOF

cat > bad/move_field.lago <<'EOF'
fc main() { let t = (String::from("a"), 1); let s = t.0; }
EOF

# Suspected hole: growing v may move the element already passed as inout
cat > bad/realloc.lago <<'EOF'
fc grow(inout v: Vec<String>) -> i64 {
    for i in 0..100 { v.push(String::from("x")); }
    return 0;
}
fc set(inout s: String, n: i64) { s.push('!'); }
fc main() {
    let mut v: Vec<String> = Vec::new();
    v.push(String::from("a"));
    set(inout v[0], grow(inout v));
}
EOF

fail=0
for f in ok/*.lago; do
    name=$(basename "$f" .lago)
    lago build "$f" || { echo "FAIL (build) $f"; fail=1; continue; }
    out=$(valgrind -q --leak-check=full --show-leak-kinds=all \
        --errors-for-leak-kinds=all --error-exitcode=99 "./$name")
    status=$?
    want=$(sed -n '1s|^// expect: ||p' "$f")
    got=$(echo $out)
    if [ $status -eq 0 ] && [ "$got" = "$want" ]; then echo "ok   $f"
    else echo "FAIL $f (status $status, got: $got)"; fail=1; fi
done

for f in bad/*.lago; do
    msg=$(lago check "$f" 2>&1)
    status=$?
    if [ $status -ne 0 ] && echo "$msg" | grep -q "line "; then echo "ok   $f"
    else echo "FAIL $f (status $status): $msg"; fail=1; fi
done
exit $fail
