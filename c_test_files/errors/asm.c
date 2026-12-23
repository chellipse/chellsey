// error: qualifiers are not allowed on file-scope `asm`
// std: gnu17
asm volatile("nop");
// ---
// error: extended `asm` is not allowed at file scope
// std: gnu17
int x;
asm("nop" : "=r"(x));
// ---
// error: duplicate `volatile` qualifier on `asm`
// std: gnu17
int main(void) { asm volatile volatile("nop"); return 0; }
// ---
// error: duplicate `inline` qualifier on `asm`
// std: gnu17
int main(void) { asm inline inline("nop"); return 0; }
// ---
// error: wide string literal is not allowed in `asm`
// std: gnu17
int main(void) { asm(L"nop"); return 0; }
// ---
// tbd: unsupported assembly instruction
// std: gnu17
int main(void) { asm("not_a_real_x86_mnemonic"); return 0; }
// ---
// tbd: unsupported assembly directive
// std: gnu17
asm(".unsupported_directive_xyz 1");
// ---
// error: output operand constraint lacks `=`
// std: gnu17
void f(int x) { asm("" : "r"(x)); }
// ---
// error: lvalue required in `asm` statement
// std: gnu17
void f(void) { asm("" : "=r"(1)); }
// ---
// error: assignment of read-only lvalue
// std: gnu17
void f(void) { const int c = 0; asm("" : "=r"(c)); }
// ---
// error: input operand constraint contains `=`
// std: gnu17
void f(int x) { asm("" :: "=r"(x)); }
// ---
// error: input operand constraint contains `+`
// std: gnu17
void f(int x) { asm("" :: "+r"(x)); }
// ---
// error: input operand constraint contains `&`
// std: gnu17
void f(int x) { asm("" :: "&r"(x)); }
// ---
// error: matching constraint references invalid operand number
// std: gnu17
void f(int x) { asm("" : "=r"(x) : "1"(x)); }
// ---
// error: duplicate `asm` operand name `a`
// std: gnu17
void f(int x, int y) { asm("" : [a] "=r"(x), [a] "=r"(y)); }
// ---
// error: duplicate `goto` qualifier on `asm`
// std: gnu17
void f(void) { asm goto goto("jmp %l0" :::: target); target:; }
// ---
// error: `asm goto` requires at least one target label
// std: gnu17
void f(void) { asm goto("nop" ::::); }
// ---
// error: use of undeclared label `missing`
// std: gnu17
void f(void) { asm goto("jmp %l0" :::: missing); }
// ---
// error: jump into the scope of an identifier with variably modified type
// std: gnu17
void f(int n) {
    asm goto("jmp %l0" :::: inside);
    {
        int vla[n];
    inside:
        (void)vla;
    }
}
