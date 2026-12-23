int printf(const char *, ...);

static int real_function(void) {
    return 5;
}
int alternate(void) __attribute__((alias("real_function")));
int fallback(void) __attribute__((weak, alias("alternate")));

extern volatile int alternate_data __attribute__((alias("real_data")));
extern volatile int weak_data __attribute__((weak, alias("alternate_data")));
volatile int real_data = 9;

static int saved __attribute__((used, retain)) = 3;
int saved_zero __attribute__((retain));
static int named __attribute__((used, retain, section(".probe_saved"))) = 4;
int discardable __attribute__((section(".probe_saved"))) = 7;
__attribute__((used, retain)) static int saved_function(void) {
    return 23;
}

int main(void) {
    alternate_data = 12;
    printf("%d %d %d %d\n", alternate(), fallback(), real_data, weak_data);
    return 0;
}
