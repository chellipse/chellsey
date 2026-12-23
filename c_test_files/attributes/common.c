extern int shared __attribute__((common, aligned(16)));
int shared;
int explicit_bss __attribute__((nocommon));
int default_storage;
int initialized __attribute__((common)) = 2;
int named __attribute__((common, section(".bss.named")));

int main(void) {
    shared = initialized;
    return shared - 2 + explicit_bss + named + default_storage;
}
