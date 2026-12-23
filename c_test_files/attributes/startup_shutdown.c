int puts(const char *);

enum { FIRST = 101 };

static void begin(void) __attribute__((constructor(FIRST)));
static void begin(void) {
    puts("begin");
}

__attribute__((constructor, destructor)) static void around_main(void) {
    puts("around main");
}

__attribute__((constructor(FIRST + 1))) static void setup(void) {
    puts("setup");
}

__attribute__((destructor(FIRST))) static void end(void) {
    puts("end");
}

int main(void) {
    puts("main");
    return 0;
}
