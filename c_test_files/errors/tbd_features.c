// tbd: labels as values are not yet supported (TBD)
int main(void) { void *p = &&out; goto *p; out: return 0; }
// ---
// tbd: computed `goto` is not yet supported (TBD)
int main(void) { void *p = 0; if (p) goto *p; return 0; }
// ---
// tbd: `asm` is not yet supported (TBD)
int main(void) { asm("nop"); return 0; }
// ---
// tbd: `asm` is not yet supported (TBD)
int main(void) { __asm__ volatile("nop"); return 0; }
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
// tbd: over-aligned local objects (> 16 bytes) in a function with variable-length arrays or alloca are not yet supported (TBD)
int main(void) { _Alignas(32) char x[4] = {1}; char *p = __builtin_alloca(x[0]); return p == x; }
