/* C11 anonymous structure and union members: their members are found as if
   they were members of the containing record. */
struct vec {
    int kind;
    union {
        struct {
            int x;
            int y;
        };
        int xy[2];
    };
    struct {
        char r, g, b;
    } color;
};

static_assert(sizeof(struct vec) == 16);
static_assert(__builtin_offsetof(struct vec, y) == 8);
static_assert(__builtin_offsetof(struct vec, xy[1]) == 8);

int main(void) {
    struct vec v;
    v.kind = 1;
    v.x = 5;
    v.y = 7;
    v.color.r = 1;
    v.color.g = 2;
    v.color.b = 3;
    struct vec *p = &v;
    p->xy[0] += 10;
    if (v.x != 15 || p->y != 7)
        return 1;
    struct vec w = v;
    w.xy[1] = 0;
    return v.x + v.y + w.y + w.color.b + v.kind;
}
