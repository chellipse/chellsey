/* Member access through `.` and `->`, member lvalues, compound updates on
   members, and the address of a member. */
struct point {
    int x;
    int y;
};

struct rect {
    struct point lo;
    struct point hi;
    char tag;
};

static_assert(sizeof(struct point) == 8);

int main(void) {
    struct point p;
    p.x = 3;
    p.y = 4;
    p.x += 2;
    p.y++;
    --p.y;

    struct point *pp = &p;
    pp->x *= 3;
    (*pp).y -= 1;

    int *py = &p.y;
    *py += 100;

    struct rect r;
    r.lo.x = 1;
    r.lo.y = 2;
    r.hi.x = 10;
    r.hi.y = 20;
    r.tag = 'r';
    struct rect *rp = &r;
    int area = (rp->hi.x - rp->lo.x) * (rp->hi.y - r.lo.y);
    struct point *hi = &rp->hi;
    hi->x++;

    if (p.x != 15 || p.y != 103)
        return 1;
    if (area != 162 || r.hi.x != 11 || r.tag != 'r')
        return 2;
    if ((char *)&r.hi - (char *)&r != 8)
        return 3;
    return 0;
}
