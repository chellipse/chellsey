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
// tbd: `weak` attribute is not yet supported (TBD)
__attribute__((weak)) int f(void) { return 0; }
int main(void) { return f(); }
// ---
// tbd: `constructor` attribute is not yet supported (TBD)
__attribute__((constructor)) int f(void) { return 0; }
int main(void) { return f(); }
