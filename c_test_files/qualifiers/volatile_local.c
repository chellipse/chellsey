typedef volatile int VolatileInt;
typedef int Vector[2][2];
struct Pair { int first, second; };

static int sum(volatile int n)
{
    volatile int a = 0;
    int volatile b = 1;
    VolatileInt c = 2;
    volatile Vector array = {{3, 4}, {5, 6}};
    volatile struct Pair pair = {7, 8};
    volatile int *pointer = &a;
    static volatile int bias = 9;

    while (n > 0) {
        *pointer += n;
        b += 2;
        c += b;
        --n;
    }
    return a + b + c + array[1][0] + pair.second + bias;
}

int main(void)
{
    return sum(3) != 52;
}
