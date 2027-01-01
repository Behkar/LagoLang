#!/bin/sh
cd tests
mkdir -p probe

cat > probe/assign.lago <<'EOF'
fc grow(inout v: Vec<String>) -> String {
    for i in 0..100 { v.push(String::from("x")); }
    return String::from("new");
}
fc main() {
    let mut v: Vec<String> = Vec::new();
    v.push(String::from("a"));
    v[0] = grow(inout v);
    print(v[0]);
}
EOF

sed 's/v\[0\] = grow(inout v);/v[0].push_str(grow(inout v));/' \
    probe/assign.lago > probe/method.lago

cat > probe/self.lago <<'EOF'
fc main() {
    let mut s = String::from("abcdefgh");
    for i in 0..4 { s.push_str(s); }
    print(len(s));
}
EOF

for f in probe/*.lago; do
    echo "== $f"
    name=$(basename "$f" .lago)
    lago build "$f" && valgrind -q --leak-check=full "./$name"
done
