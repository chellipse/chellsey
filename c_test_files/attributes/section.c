int puts(const char *);

extern int first __attribute__((section(".probe_data")));
int first = 7;
int second __attribute__((__section__(".probe_data")));
const int answer __attribute__((section(".probe_ro"))) = 11;
const int *const ptr __attribute__((section(".probe_ptr"))) = &answer;
int zeros[4] __attribute__((section(".bss.probe"))) = {0};
_Thread_local int tls __attribute__((section(".tbss.probe")));

static int read_answer(void) __attribute__((section(".probe_code")));
static int read_answer(void) {
    return first + *ptr;
}

__attribute__((section(".probe_other"))) static void set_second(void) {
    second = read_answer();
}

__attribute__((section(".text"))) int main(void) {
    set_second();
    if (second != 18 || zeros[3] || tls)
        return 1;
    puts("named sections");
    return 0;
}
