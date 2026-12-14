// std: c17
// An enumeration type is compatible, for _Generic, with its
// underlying integer type: the fixed type of a fixed enumeration, or
// the type gcc/clang choose for an unfixed one (`unsigned int` when
// every enumerator is non-negative, else a signed type). Enumerator
// constants carry their settled type (`int`, or the fixed/compatible
// type when the values need it).
int printf(const char *, ...);

enum U : unsigned int { UA = 1 };
enum I : int { IA = 1 };
enum N { NA = 1 };
enum Neg { NEA = -1 };
enum Big { BA = 3000000000u };

int main(void) {
    enum U u = UA;
    enum I i = IA;
    enum N n = NA;
    enum Neg ng = NEA;
    enum Big b = BA;
    int fails = 0;
    if (_Generic(u, unsigned int: 1, default: 2) != 1) fails += 1;
    if (_Generic(u, int: 1, default: 2) != 2) fails += 2;
    if (_Generic(u, enum U: 3, default: 2) != 3) fails += 4;
    if (_Generic(i, int: 1, default: 2) != 1) fails += 8;
    if (_Generic(n, unsigned int: 1, default: 2) != 1) fails += 16;
    if (_Generic(n, int: 1, enum N: 3, default: 2) != 3) fails += 32;
    if (_Generic(ng, int: 1, default: 2) != 1) fails += 64;
    if (_Generic(b, unsigned int: 1, default: 2) != 1) fails += 128;
    if (_Generic(b, long: 1, default: 2) != 2) fails += 256;
    if (_Generic(UA, unsigned int: 1, int: 2, default: 4) != 1) fails += 512;
    if (_Generic(UA, enum U: 3, default: 4) != 3) fails += 1024;
    if (_Generic(NA, enum N: 3, int: 2, default: 4) != 2) fails += 2048;
    if (_Generic(NEA, enum Neg: 3, default: 4) != 3) fails += 4096;
    if (_Generic(BA, enum Big: 3, default: 4) != 3) fails += 8192;
    printf("%d\n", fails);
    return fails;
}
