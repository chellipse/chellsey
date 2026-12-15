/* Locals live across irregular control flow: a loop entered in the middle
   by goto (an irreducible cycle), switch fallthrough and Duff's device,
   short-circuit and conditional operators, and statement expressions. */
int printf(const char *, ...);

static int two_entries(int k) {
    int a = 0, b = 100;
    if (k & 1)
        goto inside;
top:
    a += 3;
inside:
    b -= 7;
    if (b > a)
        goto top;
    return a * 1000 + b;
}

static int fallthrough(int sel) {
    int x = 1, y = 0;
    switch (sel) {
    case 0:
        x += 10;
    case 1:
        y = x * 2;
    case 2:
        x += y;
        break;
    case 3 ... 5:
        y = -x;
        break;
    default:
        x = y = 9;
    }
    return x * 100 + y;
}

static int duff(int count) {
    int sum = 0, v = 1;
    int n = (count + 3) / 4;
    switch (count % 4) {
    case 0:
        do {
            sum += v++;
    case 3:
            sum += v++;
    case 2:
            sum += v++;
    case 1:
            sum += v++;
        } while (--n > 0);
    }
    return sum;
}

static int logic(int a, int b) {
    int hits = 0;
    int r = (a > 0 && b > 0) ? a + b : (a || b) ? a - b : 42;
    if (a > b || (hits++, b == 3))
        hits += 10;
    int m = ({ int t = a * b; t > 20 ? t - 20 : t; });
    return r * 10000 + hits * 100 + m;
}

int main(void) {
    printf("%d %d\n", two_entries(0), two_entries(1));
    for (int s = 0; s < 7; s++)
        printf("%d ", fallthrough(s));
    printf("\n");
    for (int c = 1; c < 10; c++)
        printf("%d ", duff(c));
    printf("\n%d %d %d %d\n", logic(3, 4), logic(-2, 0), logic(0, 0), logic(1, 3));
    return 0;
}
