// std: gnu17

#define C __builtin_constant_p

enum { from_cond = C(1 ? -1 : *(int *)0) };
_Static_assert(from_cond == 1, "constant conditional is an ICE");
_Static_assert(C("x") == 1, "string literal address");
_Static_assert(C("x"[0]) == 0, "string indexing in an ICE");
static int static_index = C("x"[0]);
static int object;
struct pair { int first, second; };

int main(void) {
    static int local_static_index = C("x"[0]);
    volatile int n = 7;
    int calls = 0;
    if (!C(0 ? n : -1) || !C(0 && n) || !C(1 || ++calls)) return 1;
    if (!C(3 + (0 ? ++calls : 2)) || C(1 && n)) return 2;
    if (C(++calls) || calls != 0) return 3;
    if (!C((char *)0 + 7) || !C(&((struct pair *)0)->second)) return 4;
    if (!C((void *)"x") || !C(&"x"[0]) || C("x" + 1) || C(&object)) return 5;
    if (static_index != 0 || local_static_index != 0) return 6;
#ifdef __NO_INLINE__
    if (C("x"[0]) || C(L"wide"[2]) || C("x"[0] + 1)) return 8;
#else
    if (!C("x"[0]) || !C(L"wide"[2]) || !C("x"[0] + 1)) return 7;
    /* a never-mutated local with a constant initializer folds when
       optimizing (gcc); assigned or addressed locals do not here */
    {
        int cn = 7;
        if (!C(cn)) return 9;
        if (!C(cn + 1)) return 10;
    }
#endif
    return 0;
}
