int main(void) {
    int a = 3, *p = &a, b[3], c = a + *p;
    b[0] = c;
    { int a = 7, *p = &a, b[3], c = a + *p; b[0] = c; *p = b[0]; }
    int x = (x = 5), y = x, *q = &y;
    return b[0] + a + *p + *q - 17;
}
