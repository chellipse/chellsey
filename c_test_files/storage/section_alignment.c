// std: gnu17
// Named-section alignment: gcc boosts a static object's alignment to
// the largest power of two not exceeding its size (capped at 32) for
// objects of at least 8 bytes, unless explicitly aligned; smaller
// objects keep their natural alignment. Locked in by the
// elf_snapshots__section_alignment snapshot.
char a5[5] __attribute__((section(".s5")));
char a7[7] __attribute__((section(".s7")));
char a8[8] __attribute__((section(".s8")));
char a9[9] __attribute__((section(".s9")));
char a12[12] __attribute__((section(".s12")));
char a17[17] __attribute__((section(".s17")));
char a24[24] __attribute__((section(".s24")));
char a33[33] __attribute__((section(".s33")));
char a40[40] __attribute__((section(".s40")));
char a100[100] __attribute__((section(".s100")));
struct Big { char buf[40]; } big __attribute__((section(".sbig")));
struct SA { double d; char c[16]; } sa __attribute__((section(".ssa")));
char a40al[40] __attribute__((section(".s40al"), aligned(2)));
char plain40[40];
int main(void) {
    return a5[0] + a7[0] + a8[0] + a9[0] + a12[0] + a17[0] + a24[0] + a33[0] + a40[0] +
           a100[0] + big.buf[0] + (int)sa.d + a40al[0] + plain40[0];
}
