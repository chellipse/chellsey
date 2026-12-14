/* Attributes without layout effect on struct/union specifiers, members, and
   tag declarations are accepted and ignored. */
struct [[maybe_unused]] point {
    int x [[maybe_unused]];
    __attribute__((unused)) int y;
    int z __attribute__((unused)), w;
};

struct __attribute__((unused)) tagged;

union [[maybe_unused]] word {
    unsigned u;
    unsigned char b[4];
} __attribute__((unused));

int main(void) {
    struct point p;
    p.x = 1;
    p.y = 2;
    p.z = 3;
    p.w = 4;
    union word u;
    u.u = 0x01020304u;
    struct tagged *t = 0;
    return p.x + p.y + p.z + p.w + u.b[0] + (t == 0) + (int)sizeof(struct point);
}
