// std: c17
// `asm` is a keyword only in the GNU modes; ISO C leaves it an ordinary
// identifier. (The reserved `__asm__` spelling is a keyword in every mode.)
int main(void) {
    int asm = 3;
    return asm - 3;
}
