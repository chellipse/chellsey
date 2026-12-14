/* A function designator's address is an address constant (N3220 6.6p9,
   6.3.2.1p4): static function pointers — scalars, arrays of them, and
   structure members, at file and block scope — initialized with functions
   defined here, declared `static`, defined later, or found in libc, are
   relocated to those functions (`R_X86_64_64` in `.data`). */
unsigned long strlen(const char *s);

static int twice(int x) { return 2 * x; }
int negate(int x) { return -x; }
int later(int x);

int (*pick)(int) = twice;
int (*by_address)(int) = &negate;
int (*table[])(int) = {twice, negate, later, 0};
unsigned long (*libc_fn)(const char *) = strlen;

struct op {
    const char *name;
    int (*fn)(int);
};

struct op ops[] = {{"twice", twice}, {.fn = later, .name = "later"}};

int main(void) {
    static int (*local)(int) = later;
    int sum = pick(1) + by_address(2) + local(3); /* 2 - 2 + 13 = 13 */
    for (int i = 0; table[i]; i++)
        sum += table[i](10); /* 20 - 10 + 20 = 30 */
    sum += ops[1].fn(ops[0].fn(1)); /* later(2) = 12 */
    sum += (int)libc_fn(ops[1].name); /* 5 */
    return sum; /* 60 */
}

int later(int x) { return x + 10; }
