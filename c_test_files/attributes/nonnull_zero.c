// std: gnu17
__attribute__((nonnull))
static int check(int i, const char *p, ...) {
    return i + *p;
}

int main(void) {
    return check(0, "", 0);
}
