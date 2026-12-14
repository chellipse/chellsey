/* File-scope objects (N3220 6.9.2): defined with and without constant
   initializers, tentative definitions that repeat and later meet a real
   definition, `extern` declarations of objects defined further down, and
   `static` (internal-linkage) objects; every width round-trips through
   memory with its own size and signedness. */
int counter;
int counter;
int seeded = 42;
long wide = -5000000000L;
unsigned char byte = 200;
signed char neg = -3;
short half = -1234;
unsigned short uhalf = 65000;
_Bool flag = 7;
static int hidden = 9;
static long hidden_zero;
const int answer = 6 * 7;
extern int later;
int tentative_then_defined;
int tentative_then_defined = 11;
int grid[2][3];
extern int sized[];
int sized[4];
unsigned long big = 0xFFFFFFFFFFFFFFFFUL;
int folded = sizeof(long) * 2 + (3 > 2 ? 100 : 200) - (int)'a';

void bump(void) {
    counter++;
    hidden += counter;
}

int main(void) {
    bump();
    bump();
    grid[1][2] = 5;
    sized[3] = 4;
    hidden_zero -= 1;
    int sum = counter + seeded + byte + neg + half + flag + hidden + answer;
    sum += later + tentative_then_defined + grid[1][2] + sized[3] + (int)sizeof sized;
    if (wide != -5000000000L || uhalf != 65000 || big + 1 != 0 || hidden_zero != -1)
        return 1;
    /* 2 + 42 + 200 - 3 - 1234 + 1 + 12 + 42 = -938;
       + 8 + 11 + 5 + 4 + 16 = -894; folded = 16 + 100 - 97 = 19 */
    return sum + folded + 1000; /* 125 */
}

int later = 8;
