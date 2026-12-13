/* Function declarations at block scope denote the same external-linkage
   function entity (N3220 6.2.2p5) while keeping block lexical scope (6.2.1p4)
   and scoped composite visibility (6.2.7p4). */
int (*unc(void))[];

void refine_in_block(void) {
    int (*unc(void))[3];
    int (*p)[3] = unc();
    (void)p;
}

int add1(int x) { return x + 1; }

int main(void) {
    int add1(int);
    int add1(int), base = add1(3);
    int sum = base;
    {
        int add1 = 5;
        {
            int add1(int);
            sum += add1(10);
        }
        sum += add1;
    }
    for (int add1(int), i = 0; i < 2; i++) {
        sum += add1(i);
    }
    int (*q)[4] = unc();
    return sum + (q == 0);
}

int (*unc(void))[] { return 0; }
