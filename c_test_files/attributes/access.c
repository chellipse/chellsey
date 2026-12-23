static void write_values(int *values, int count)
    __attribute__((access(write_only, 1, 2)));

static void write_values(int *values, int count) {
    for (int i = 0; i < count; ++i)
        values[i] = i;
}

int main(void) {
    int values[2];
    write_values(values, 2);
    write_values((void *)0, 0);
    return values[0] + values[1] - 1;
}
