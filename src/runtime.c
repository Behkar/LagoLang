#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef struct { uint64_t len; char data[]; } Str;           /* literal */
typedef struct { uint64_t len, cap; char *data; } String;
typedef struct { uint64_t len, cap, size; char *data; } Vec;

void lago_panic(int64_t code, int64_t line) {
    static const char *const messages[] = {
        "integer overflow", "division by zero", "index out of bounds",
        "shift out of range", "pop from an empty Vec"
    };
    fflush(stdout);
    fprintf(stderr, "lago: line %lld: %s\n", (long long)line, messages[code]);
    exit(101);
}

static void *must(void *p) {
    if (!p) {
        fputs("lago: out of memory\n", stderr);
        exit(101);
    }
    return p;
}

static size_t encode(int64_t c, char *out) {
    if (c < 0x80) {
        out[0] = (char)c;
        return 1;
    }
    if (c < 0x800) {
        out[0] = (char)(0xC0 | (c >> 6));
        out[1] = (char)(0x80 | (c & 0x3F));
        return 2;
    }
    if (c < 0x10000) {
        out[0] = (char)(0xE0 | (c >> 12));
        out[1] = (char)(0x80 | ((c >> 6) & 0x3F));
        out[2] = (char)(0x80 | (c & 0x3F));
        return 3;
    }
    out[0] = (char)(0xF0 | (c >> 18));
    out[1] = (char)(0x80 | ((c >> 12) & 0x3F));
    out[2] = (char)(0x80 | ((c >> 6) & 0x3F));
    out[3] = (char)(0x80 | (c & 0x3F));
    return 4;
}

static void write_line(const char *p, uint64_t n) {
    if (n) fwrite(p, 1, n, stdout);
    putchar('\n');
}

void lago_print_int(int64_t v)   { printf("%lld\n", (long long)v); }
void lago_print_uint(uint64_t v) { printf("%llu\n", (unsigned long long)v); }
void lago_print_float(double v, int64_t digits) { printf("%.*g\n", (int)digits, v); }
void lago_print_bool(int64_t v)  { puts(v ? "true" : "false"); }
void lago_print_char(int64_t c)  { char b[4]; write_line(b, encode(c, b)); }
void lago_print_str(const Str *s)       { write_line(s->data, s->len); }
void lago_print_string(const String *s) { write_line(s->data, s->len); }

int64_t lago_str_eq(const Str *a, const Str *b) {
    return a->len == b->len && memcmp(a->data, b->data, a->len) == 0;
}

/* ----- String ----- */

static void append(String *s, const char *p, uint64_t n) {
    if (n == 0) return;
    if (s->len + n > s->cap) {
        uint64_t cap = s->cap ? s->cap : 8;
        while (cap < s->len + n) cap *= 2;
        s->data = must(realloc(s->data, cap));
        s->cap = cap;
    }
    memcpy(s->data + s->len, p, n);
    s->len += n;
}

String *lago_string_new(void) { return must(calloc(1, sizeof(String))); }

String *lago_string_from(const Str *t) {
    String *s = lago_string_new();
    append(s, t->data, t->len);
    return s;
}

String *lago_string_clone(const String *t) {
    String *s = lago_string_new();
    append(s, t->data, t->len);
    return s;
}

uint64_t lago_string_len(const String *s) { return s->len; }

int64_t lago_string_eq(const String *a, const String *b) {
    return a->len == b->len && (a->len == 0 || memcmp(a->data, b->data, a->len) == 0);
}

void lago_string_push(String *s, int64_t c) { char b[4]; append(s, b, encode(c, b)); }
void lago_string_push_str(String *s, const Str *t)  { append(s, t->data, t->len); }
void lago_string_append(String *s, const String *t) { append(s, t->data, t->len); }

void lago_string_free(String *s) {
    if (!s) return; /* moved-from */
    free(s->data);
    free(s);
}

/* ----- Vec ----- */

Vec *lago_vec_new(uint64_t size) {
    Vec *v = must(calloc(1, sizeof(Vec)));
    v->size = size;
    return v;
}

void *lago_vec_push(Vec *v) {
    if (v->len == v->cap) {
        uint64_t cap = v->cap ? v->cap * 2 : 4;
        if (cap > SIZE_MAX / v->size) must(NULL);
        v->data = must(realloc(v->data, cap * v->size));
        v->cap = cap;
    }
    return v->data + v->len++ * v->size;
}

void *lago_vec_pop(Vec *v, int64_t line) {
    if (v->len == 0) lago_panic(4, line);
    return v->data + --v->len * v->size;
}

void *lago_vec_at(Vec *v, uint64_t i, int64_t line) {
    if (i >= v->len) lago_panic(2, line);
    return v->data + i * v->size;
}

uint64_t lago_vec_len(const Vec *v) { return v ? v->len : 0; }

Vec *lago_vec_clone(const Vec *old) {
    Vec *v = lago_vec_new(old->size);
    if (old->len) {
        v->data = must(malloc(old->len * old->size));
        memcpy(v->data, old->data, old->len * old->size);
        v->len = v->cap = old->len;
    }
    return v;
}

void lago_vec_free(Vec *v) {
    if (!v) return; /* moved-from */
    free(v->data);
    free(v);
}

void lago_main(void);
int main(void) { lago_main(); return 0; }
