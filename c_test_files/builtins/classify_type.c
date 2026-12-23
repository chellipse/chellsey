// std: gnu23

typedef int Function(void);
typedef int Array[2];
enum Tag { zero, one };
struct Incomplete;
union Either { int i; float f; };

static int f(void) { return 0; }

_Static_assert(__builtin_classify_type(void) == 0, "void");
_Static_assert(__builtin_classify_type(enum Tag) == 3, "enum");
_Static_assert(__builtin_classify_type(_Bool) == 4, "bool");
_Static_assert(__builtin_classify_type(_Complex double) == 9, "complex");
_Static_assert(__builtin_classify_type(Function) == 10, "function");
_Static_assert(__builtin_classify_type(struct Incomplete) == 12, "struct");
_Static_assert(__builtin_classify_type(union Either) == 13, "union");
_Static_assert(__builtin_classify_type(Array) == 14, "array");
_Static_assert(__builtin_classify_type(nullptr) == -1, "nullptr");

int main(void) {
    int n = 3;
    int a[n];
    enum Tag tag = one;
    struct { unsigned int bit : 1; } b = { 1 };
    if (__builtin_classify_type(n++) != 1 || __builtin_classify_type(b.bit) != 1 ||
        __builtin_classify_type(tag) != 1 || __builtin_classify_type((_Bool)0) != 1 ||
        __builtin_classify_type(a) != 5 || __builtin_classify_type(f) != 5 ||
        __builtin_classify_type(int[n++]) != 14 ||
        __builtin_classify_type((n++, 1.0)) != 8 ||
        __builtin_classify_type(1, n++) != 1)
        return 1;
    return n != 4;
}
