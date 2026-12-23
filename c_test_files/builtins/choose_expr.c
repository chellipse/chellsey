#define CHOOSE __builtin_choose_expr

enum { choice = CHOOSE(0, 1 / 0, 11) };
_Static_assert(CHOOSE(1, 2, 2.0) == 2, "chosen integer constant");
_Static_assert(_Generic(CHOOSE(0, 1L, 2), int: 1, default: 0), "chosen type");

static int selected(int x) { return x + choice; }

int main(void) {
    int n = 0, v = 2, a[4];
    struct { int member; } s = { 0 };
    CHOOSE(1, v, n) = 7;
    CHOOSE(0, s.member, CHOOSE(1, s, s).member) = 3;
    if (CHOOSE(1, v, ++n) != 7 || n != 0 || s.member != 3) return 1;
    if (&CHOOSE(0, n, v) != &v || sizeof CHOOSE(1, a, v) != sizeof a) return 2;
    if (CHOOSE(1, selected, v)(v) != 18) return 3;
    CHOOSE(0, (void)++n, (void)++v);
    return n != 0 || v != 8;
}
