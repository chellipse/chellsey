/* Unevaluated operands involving variable length array types:
   `sizeof(sizeof(int[n++]))`, `_Alignof` of VLA and pointer-to-VLA types,
   `_Generic` controlling expressions and unselected associations, `sizeof`
   of non-VLA expressions containing VLA type names in casts (including
   pointer arithmetic on them), and `sizeof` of pointer-to-VLA type names
   must all yield compile-time constants without stepping `n`. Evaluated
   `sizeof` on dereferenced pointer-to-VLA casts, VLA type names, and
   `register` VLAs still compute the run-time size. */
int printf(const char *, ...);

int main(void) {
    int n = 3;
    int buf[24];
    for (int i = 0; i < 24; i++)
        buf[i] = i;
    void *vp = buf;

    _Static_assert(sizeof(sizeof(int[n++])) == sizeof(unsigned long), "sizeof sizeof VLA");
    _Static_assert(_Alignof(int[n++]) == _Alignof(int), "alignof VLA");
    _Static_assert(_Alignof(int (*)[n++]) == _Alignof(void *), "alignof ptr-to-VLA");
    _Static_assert(sizeof((int (*)[n++])0) == sizeof(void *), "sizeof cast ptr-to-VLA");
    _Static_assert(sizeof((int (*)[n++])0 + 1) == sizeof(void *), "sizeof cast ptr step");
    _Static_assert(sizeof((int (*)[n++])0 - (int (*)[n++])0) == sizeof(long),
                   "sizeof cast ptr diff");
    _Static_assert(sizeof(int (*)[n++]) == sizeof(void *), "sizeof ptr-to-VLA type");
    _Static_assert(sizeof(int (*[3])[n++]) == 3 * sizeof(void *), "sizeof array of ptr-to-VLA");

    unsigned long s1 = sizeof(sizeof(int[n++]));
    unsigned long s2 = _Alignof(int[n++]);
    unsigned long s3 = _Alignof(int (*)[n++]);
    unsigned long s4 = sizeof((int (*)[n++])vp);
    unsigned long s5 = sizeof((int (*)[n++])vp + 1);
    unsigned long s6 = sizeof((int (*)[n++])vp - (int (*)[n++])vp);
    unsigned long s7 = sizeof(sizeof(*(int (*)[n++])vp));
    unsigned long s8 = sizeof(sizeof(((int (*)[n++])vp)[1]));
    unsigned long s9 = sizeof(int (*)[n++]);
    unsigned long s10 = sizeof(int (*[3])[n++]);
    unsigned long s11 = sizeof(({ int a[n++]; a[0] = 1; a[0]; }));

    int g1 = _Generic(sizeof(int[n++]), unsigned long: 1, default: 0);
    int g2 = _Generic((int (*)[n++])vp, int (*)[5]: 1, default: 0);
    int g3 = _Generic((int (*)[n++])vp + 1, int (*)[5]: 1, default: 0);
    int g4 = _Generic(0, int: 7, default: (int)sizeof(int[n++]));
    int g5 = _Generic(0, int: 9, default: (int)((int (*)[n++])vp + 1 != 0));

    printf("uneval n=%d s=%lu,%lu,%lu,%lu,%lu,%lu,%lu,%lu,%lu,%lu,%lu g=%d,%d,%d,%d,%d\n",
           n, s1, s2, s3, s4, s5, s6, s7, s8, s9, s10, s11, g1, g2, g3, g4, g5);

    /* Evaluated `sizeof` of VLA operands and type names */
    unsigned long e1 = sizeof(int[n++]);
    unsigned long e2 = sizeof(*(int (*)[n++])vp);
    unsigned long e3 = sizeof(((int (*)[n++])vp)[1]);
    int m = 2;
    unsigned long e4 = sizeof(int (*[n++])[m++]);
    unsigned long e5 = sizeof(struct local_vla_s { int x; int y; }[n++]);
    register int reg_vla[n];
    unsigned long e6 = sizeof reg_vla;
    unsigned long e7 = sizeof(sizeof reg_vla);
    printf("eval n=%d m=%d e=%lu,%lu,%lu,%lu,%lu,%lu,%lu\n",
           n, m, e1, e2, e3, e4, e5, e6, e7);
    return 0;
}
