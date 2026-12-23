volatile int seen;
int number = 2;

int reads_value(void) __attribute__((pure));
int reads_value(void) {
    return number;
}

int double_value(int x) __attribute__((const));
int double_value(int x) {
    return x * 2;
}

int *pointer(void) __attribute__((returns_nonnull));
int *pointer(void) {
    ++seen;
    return &number;
}

int main(void) {
    reads_value();
    double_value(++seen);
    if (pointer() == (void *)0)
        return 1;
    return seen != 2;
}
