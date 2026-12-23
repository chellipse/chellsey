// std: gnu17
// GNU `packed` enumerations take the smallest integer type holding
// their values, in every placement gcc accepts: on the specifier,
// trailing a defining declaration, or trailing a standalone one.

enum __attribute__((packed)) e1 { A1, B1 };
enum e2 { A2 = 200 } __attribute__((packed)) x2;
enum e3 { A3, B3 } __attribute__((packed));
enum { A4 = 70000 } __attribute__((packed)) x4;
enum __attribute__((packed)) e5 { A5 = -200 };

struct S {
    char c;
    enum e1 e;
};

static int cls1(enum e1 e) { return _Generic(e, unsigned char: 1, default: 0); }
static int cls5(enum e5 e) { return _Generic(e, short: 1, signed char: 2, default: 0); }

int main(void) {
    if (sizeof(enum e1) != 1 || _Alignof(enum e1) != 1) return 1;
    if (sizeof(enum e2) != 1) return 2;
    if (sizeof(enum e3) != 1) return 3;
    if (sizeof x4 != 4) return 4;
    if (sizeof(enum e5) != 2) return 5;
    if (sizeof(struct S) != 2) return 6;

    enum e1 v = B1;
    if (v != 1 || cls1(v) != 1) return 7;
    if (cls5(A5) != 1) return 8;
    x2 = A2;
    if (x2 != 200) return 9;
    return 0;
}
