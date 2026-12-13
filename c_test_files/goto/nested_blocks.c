/* Forward and backward gotos across nested blocks that shadow the same local
   name; labels have function scope (6.2.1p3) while each object keeps its own
   block scope. */
int main(void) {
    int total = 0;
    int x = 1;
    goto enter_inner;

outer_back:
    total += x; /* outer x = 1 -> total becomes 31 */
    goto finish;

    {
        int x = 10;
    enter_inner:
        x = 10;
        total += x; /* +10 -> 10 */
        {
            int x = 20;
            total += x; /* +20 -> 30 */
            goto outer_back;
        }
    }

finish:
    return total + x; /* 31 + 1 = 32 */
}
