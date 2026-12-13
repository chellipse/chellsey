// tbd: attributes `[[...]]` are not yet supported (TBD)
[[nodiscard]] int f(void) { return 0; }
int main(void) { return f(); }
// ---
// tbd: attributes `[[...]]` are not yet supported (TBD)
int main(void) { [[maybe_unused]] int x = 0; return 0; }
// ---
// tbd: attributes `[[...]]` are not yet supported (TBD)
int main(void) { int x [[maybe_unused]] = 0; return x; }
// ---
// tbd: attributes `[[...]]` are not yet supported (TBD)
int main(void) {
    switch (0) {
    case 0:
        [[fallthrough]];
    default:
        return 0;
    }
}
// ---
// tbd: `alignas` is not yet supported (TBD)
int main(void) { alignas(8) int x = 0; return x; }
// ---
// tbd: `alignas` is not yet supported (TBD)
int main(void) { _Alignas(long) int x = 0; return x; }
// ---
// tbd: `_Generic` selections are not yet supported (TBD)
int main(void) { return _Generic(1, int: 0, default: 1); }
// ---
// tbd: compound literals are not yet supported (TBD)
int main(void) { return (int){0}; }
// ---
// tbd: brace initializers are not yet supported (TBD)
int main(void) { int a[3] = {1, 2, 3}; return a[0] - 1; }
// ---
// tbd: brace initializers are not yet supported (TBD)
int main(void) { int x = {0}; return x; }
// ---
// tbd: `__attribute__` is not yet supported (TBD)
__attribute__((noinline)) int f(void) { return 0; }
int main(void) { return f(); }
// ---
// tbd: `__attribute__` is not yet supported (TBD)
int main(void) { int x __attribute__((unused)) = 0; return x; }
// ---
// tbd: `__attribute__` is not yet supported (TBD)
int f(void) __attribute__((noinline));
int f(void) { return 0; }
int main(void) { return f(); }
// ---
// tbd: statement expressions are not yet supported (TBD)
int main(void) { return ({ int y = 0; y; }); }
// ---
// tbd: case ranges are not yet supported (TBD)
int main(void) {
    switch (2) {
    case 1 ... 3:
        return 0;
    }
    return 1;
}
// ---
// tbd: labels as values are not yet supported (TBD)
int main(void) { void *p = &&out; goto *p; out: return 0; }
// ---
// tbd: computed `goto` is not yet supported (TBD)
int main(void) { void *p = 0; if (p) goto *p; return 0; }
// ---
// tbd: `static` and type qualifiers in array declarators are not yet supported (TBD)
int f(int a[static 3]) { return a[0]; }
int main(void) { int a[3]; a[0] = 0; return f(a); }
// ---
// tbd: `static` and type qualifiers in array declarators are not yet supported (TBD)
int f(int a[const 3]) { return a[0]; }
int main(void) { int a[3]; a[0] = 0; return f(a); }
// ---
// tbd: `asm` is not yet supported (TBD)
int main(void) { asm("nop"); return 0; }
// ---
// tbd: `asm` is not yet supported (TBD)
int main(void) { __asm__ volatile("nop"); return 0; }
// ---
// tbd: `asm` is not yet supported (TBD)
int f(void) __asm__("g");
int main(void) { return 0; }
// ---
// tbd: this type specifier is not yet supported (TBD)
int main(void) { typeof(1) x = 0; return x; }
// ---
// tbd: this type specifier is not yet supported (TBD)
int main(void) { __typeof__(1) x = 0; return x; }
// ---
// tbd: this type specifier is not yet supported (TBD)
int main(void) { _Atomic int x = 0; return x; }
// ---
// tbd: `auto` type inference is not yet supported (TBD)
int main(void) { auto x = 0; return x; }
