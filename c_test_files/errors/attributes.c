// error: `nodiscard` attribute does not take any arguments
[[nodiscard(1)]] int f(void) { return 0; }
int main(void) { return f(); }
// ---
// error: `maybe_unused` attribute does not take any arguments
int main(void) { [[maybe_unused(1)]] int x = 0; return x; }
// ---
// error: parentheses must be omitted if attribute argument list is empty
[[nodiscard()]] int f(void) { return 0; }
int main(void) { return f(); }
// ---
// error: expected string literal in `deprecated` attribute
[[deprecated(1)]] int f(void) { return 0; }
int main(void) { return f(); }
// ---
// error: expected string literal in `deprecated` attribute
[[deprecated("a", "b")]] int f(void) { return 0; }
int main(void) { return f(); }
// ---
// error: `fallthrough` attribute does not take any arguments
int main(void) {
    switch (0) {
    case 0:
        [[fallthrough(1)]];
    default:
        return 0;
    }
}
// ---
// error: deprecated message is not a string
__attribute__((deprecated(1))) int f(void) { return 0; }
int main(void) { return f(); }
// ---
// error: attributes should be specified before the declarator in a function definition
int f(void) __attribute__((noinline)) { return 0; }
int main(void) { return f(); }
// ---
// error: expected an attribute name
[[a::b::c]] int f(void) { return 0; }
int main(void) { return f(); }
// ---
// tbd: `aligned` attribute is not yet supported (TBD)
__attribute__((aligned(16))) int f(void) { return 0; }
int main(void) { return f(); }
// ---
// tbd: `packed` attribute is not yet supported (TBD)
int main(void) { __attribute__((packed)) int x = 0; return x; }
// ---
// tbd: `section` attribute is not yet supported (TBD)
__attribute__((section(".text"))) int f(void) { return 0; }
int main(void) { return f(); }
// ---
// error: weak declaration of `sx` must be public
static __attribute__((weak)) int sx = 1;
int main(void) { return sx; }
// ---
// error: weak declaration of `f` must be public
__attribute__((weak)) static int f(void) { return 1; }
int main(void) { return f(); }
// ---
// tbd: `constructor` attribute is not yet supported (TBD)
__attribute__((constructor)) int f(void) { return 0; }
int main(void) { return f(); }
// ---
// error: unknown machine mode `BOGUS`
typedef int A __attribute__((mode(BOGUS)));
int main(void) { A x = 1; return (int)sizeof(x); }
// ---
// tbd: `mode(TI)` attribute is not yet supported (TBD)
typedef int A __attribute__((mode(TI)));
int main(void) { A x = 1; return (int)sizeof(x); }
// ---
// error: wrong number of arguments specified for `mode` attribute
typedef int A __attribute__((mode()));
int main(void) { A x = 1; return (int)sizeof(x); }
// ---
// error: mode `SI` applied to inappropriate type
typedef float F __attribute__((mode(SI)));
int main(void) { F x = 1; return (int)sizeof(x); }
// ---
// error: mode `QI` applied to inappropriate type
typedef _Bool B __attribute__((mode(QI)));
int main(void) { B x = 1; return (int)sizeof(x); }
// ---
// error: mode `QI` applied to inappropriate type
__attribute__((mode(QI))) int f(void) { return 1; }
int main(void) { return f(); }
// ---
// error: invalid pointer mode `QI`
int *p __attribute__((mode(QI)));
int main(void) { return p != 0; }
// ---
// error: mode `QI` applied to inappropriate type
__attribute__((mode(QI))) int arr[3];
int main(void) { return (int)sizeof(arr); }
