/* Calls to libc's variadic printf/snprintf: the default argument promotions
   (char/short/_Bool to int, float to double), mixed integer/pointer/double
   arguments, more than 6 integer and more than 8 floating arguments (stack
   passing past the registers), and `%al` counting the vector registers. */

int printf(const char *fmt, ...);
int snprintf(char *buf, unsigned long n, const char *fmt, ...);
int puts(const char *s);

int main(void) {
    /* promotions: char, short, unsigned char, _Bool, float */
    char c = 'q';
    short s = -1234;
    unsigned char uc = 250;
    bool b = 1;
    float fl = 0.75f;
    if (printf("%c %d %d %d %f\n", c, s, uc, b, fl) != 23)
        return 1;

    /* long, unsigned, pointer-sized and double mixed */
    long big = -9000000000L;
    unsigned u = 4000000000u;
    double d = -2.5;
    printf("%ld %u %g %x\n", big, u, d, 255);

    /* ten integers: four of them travel on the stack */
    printf("%d,%d,%d,%d,%d,%d,%d,%d,%d,%d\n", 1, -2, 3, -4, 5, -6, 7, -8, 9, -10);

    /* twelve doubles: four on the stack, %al = 8 */
    printf("%g %g %g %g %g %g %g %g %g %g %g %g\n", 0.5, 1.5, 2.5, 3.5, 4.5, 5.5, 6.5, 7.5,
           8.5, 9.5, 10.5, 11.5);

    /* interleaved: ints and doubles share the stack area in order */
    const char *mix = "%d %g %d %g %d %g %d %g %d %g %d %g %d %g\n";
    printf(mix, 1, 0.25, 2, 0.5, 3, 0.75, 4, 1.0, 5, 1.25, 6, 1.5, 7, 1.75);
    printf(mix, 1, 0.25f, 2, 0.5f, 3, 0.75f, 4, 1.0f, 5, 1.25f, 6, 1.5f, 7, 1.75f);

    /* snprintf into a buffer, then print it back through %s */
    char buf[64];
    if (snprintf(buf, sizeof buf, "%d/%g", 42, 0.125) != 8)
        return 2;
    puts(buf);
    printf("%s|%p\n", buf, (void *)0);

    /* long double travels in memory even through `...` */
    printf("%.3Lf %d %.1Lf\n", 2.5L, 7, -0.25L);

    /* only the format: no variadic arguments at all, %al = 0 */
    printf("ok\n");
    return 0;
}
