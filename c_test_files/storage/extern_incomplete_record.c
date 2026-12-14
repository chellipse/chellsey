/* An `extern` object of a structure or union type still incomplete at its
   declaration (N3220 6.7p7 asks completeness only of a definition): its
   address is already an address constant, and the definition after the
   type's completion defines the same entity. */
struct late;
extern struct late v;
struct late *pv = &v;
struct late {
    int a, b;
};
struct late v = {3, 4};

union u;
extern union u uu;
union u {
    int i;
    char c;
} uu = {.c = 9};

int main(void) {
    return pv->b + v.a + uu.i; /* 4 + 3 + 9 = 16 */
}
