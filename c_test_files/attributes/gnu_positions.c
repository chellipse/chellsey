int f(__attribute__((unused)) int a, int b __attribute__((unused)))
{
    return a + b;
}

int main(void)
{
    int v = 20;
    if (f(1, 2) + v != 23) {
        return 1;
    }
    if (sizeof(__attribute__((unused)) int) != 4) {
        return 2;
    }
    if ((__attribute__((unused)) int)3 != 3) {
        return 3;
    }
    return 0;
}
