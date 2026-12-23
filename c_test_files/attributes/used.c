static inline __attribute__((used, no_reorder)) int emit_first(void) {
    return 1;
}

static __attribute__((used, no_reorder)) int emit_second(void) {
    return 2;
}

static int first __attribute__((used, no_reorder)) = 1;
static int second __attribute__((used, no_reorder)) = 2;
typedef int quiet __attribute__((unused));
int exported __attribute__((externally_visible));

int main(void) {
    return 0;
}
