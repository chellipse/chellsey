static int implementation(int n) {
    return n + 2;
}

static int (*resolve(void))(int) {
    return implementation;
}

int selected(int) __attribute__((ifunc("resolve")));

int main(void) {
    return selected(3) - 5;
}
