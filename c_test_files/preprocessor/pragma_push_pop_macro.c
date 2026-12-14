/* gcc's `#pragma push_macro("NAME")` / `#pragma pop_macro("NAME")`: a
   per-name stack of saved definitions, where "undefined" is a state that is
   saved and restored too, and popping an empty stack does nothing. */
int main(void) {
#define X 1
#pragma push_macro("X")
#undef X
#define X 2
    int a = X; /* 2 */
#pragma pop_macro("X")
    int b = X; /* 1 */

    /* nested pushes restore in LIFO order */
#pragma push_macro("X")
#undef X
#define X 10
#pragma push_macro("X")
#undef X
#define X 20
    int c = X; /* 20 */
#pragma pop_macro("X")
    int d = X; /* 10 */
#pragma pop_macro("X")
    int e = X; /* 1 */

    /* push of an undefined name; pop makes it undefined again */
#pragma push_macro("Y")
#define Y 3
    int f = Y; /* 3 */
#pragma pop_macro("Y")
#ifdef Y
    int g = 100;
#else
    int g = 4;
#endif

    /* pop with nothing pushed is a no-op */
#pragma pop_macro("X")
#pragma pop_macro("NEVER")
    int h = X; /* 1 */

    /* function-like definitions are saved whole */
#define F(p) ((p) * 2)
#pragma push_macro("F")
#undef F
#define F(p, q) ((p) + (q))
    int i = F(5, 6); /* 11 */
#pragma pop_macro("F")
    int j = F(7); /* 14 */

    /* stacks are per name */
#define Z 30
#pragma push_macro("X")
#pragma push_macro("Z")
#undef X
#undef Z
#define X 40
#define Z 50
#pragma pop_macro("X")
    int k = X + Z; /* 1 + 50 */
#pragma pop_macro("Z")
    int l = Z; /* 30 */

    /* a skipped group's pragmas are not executed */
#if 0
#pragma push_macro("X")
#pragma pop_macro("Z")
#endif
    int m = Z; /* 30 */

    /* predefined macros are unaffected */
#pragma push_macro("__LINE__")
#pragma pop_macro("__LINE__")
    int n = __LINE__; /* 74 */

    /* trailing comments are not extra tokens */
#pragma push_macro("X") /* comment */
#undef X
#pragma pop_macro("X")
    int o = X; /* 1 */

    return a + b + c + d + e + f + g + h + i + j + k + l + m + n + o - 200;
}
