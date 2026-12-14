/* N3220 6.10.9 `_Pragma ( string-literal )`: the operand is destringized
   and processed as a `#pragma` line's tokens, wherever the operator is met
   while rescanning text, including in macro expansions. Its operand tokens
   are taken after macro replacement (as in gcc). Unknown pragmas have no
   effect. */
#define X 1
#define DO_PRAGMA(x) _Pragma(#x)
#define SAVE_X DO_PRAGMA(push_macro("X"))
#define RESTORE_X _Pragma("pop_macro(\"X\")")

_Pragma("chellsey_unknown_pragma with \"strings\" and \\ backslashes")
_Pragma("STDC FP_CONTRACT ON")
DO_PRAGMA(another unknown pragma)

int main(void) {
    SAVE_X
#undef X
#define X 2
    int a = X; /* 2 */
    RESTORE_X
    int b = X; /* 1 */

    /* mid-line: the pragma takes effect between the tokens around it */
#pragma push_macro("X")
#undef X
#define X 5
    int c = X _Pragma("pop_macro(\"X\")") + X; /* 5 + 1 */

    /* in a macro argument, the operator runs when the substituted argument
       is rescanned, once per use */
#pragma push_macro("X")
#pragma push_macro("X")
#undef X
#define X 7
#define AROUND(p) X p X
    int d = AROUND(_Pragma("pop_macro(\"X\")") +); /* 7 + 1 */
#undef X
#define X 9
#define TWICE(p) X p X p X
    int e = TWICE(+ _Pragma("pop_macro(\"X\")")); /* 9 + 1 + 1 */

    /* operand from macro replacement, and spanning lines */
#define PRAGMA_NAME _Pragma
#define OPERAND ("unknown")
#define STRING "unknown"
    PRAGMA_NAME("unknown")
    _Pragma OPERAND
    _Pragma(STRING)
    _Pragma(
        "unknown"
    )
    _Pragma(L"unknown")

#if defined(_Pragma)
    int f = 3;
#else
    int f = 100;
#endif

    return a + b + c + d + e + f + X;
}
