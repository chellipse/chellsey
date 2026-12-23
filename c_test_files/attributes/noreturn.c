void exit(int) __attribute__((noreturn));
int puts(const char *);

static _Noreturn __attribute__((noinline)) void finish(int status) {
    exit(status);
}

int main(void) {
    finish(0);
    puts("unreachable");
}
