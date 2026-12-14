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
