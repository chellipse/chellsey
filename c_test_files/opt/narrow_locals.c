/* Narrow and unsigned locals whose values cross joins and back edges:
   every read must see the value a store into that type produced
   (wraparound, sign, _Bool normalization), whatever wider value was
   assigned to it. */
int printf(const char *, ...);

static int chars(int n) {
    signed char sc = 100;
    unsigned char uc = 250;
    short s = 32000;
    unsigned short us = 65530;
    int acc = 0;
    for (int i = 0; i < n; i++) {
        sc += 20;
        uc += 3;
        s += 500;
        us = us + 4;
        acc += sc + uc + s + us;
    }
    return acc;
}

static long mixed(long v) {
    unsigned u = v;
    int i = v;
    unsigned char c = v;
    signed char d = c;
    long sum = 0;
    if (v & 1) {
        u = u * 3 + 1;
        c = c + 200;
    } else {
        i = i - 7;
        d = d * 2;
    }
    sum += u;
    sum += i;
    sum += c;
    sum += d;
    return sum;
}

static int flags(int n) {
    _Bool any = 0, all = 1;
    int count = 0;
    for (int i = 0; i < n; i++) {
        _Bool odd = i & 1;
        any = any || odd;
        all = all && (i < 5);
        count += odd + any * 2 + all * 4;
    }
    return count;
}

static unsigned hash(const char *s) {
    unsigned h = 2166136261u;
    unsigned char c;
    while ((c = *s++) != 0) {
        h ^= c;
        h *= 16777619u;
    }
    return h;
}

int main(void) {
    printf("%d %d\n", chars(3), chars(40));
    printf("%ld %ld %ld %ld\n", mixed(0), mixed(255), mixed(-3), mixed(70000));
    printf("%d %d\n", flags(4), flags(9));
    printf("%u %u\n", hash("mem2reg"), hash(""));
    return 0;
}
