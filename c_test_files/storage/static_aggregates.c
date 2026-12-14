/* Brace initializers for arrays, structures and unions of static storage
   duration (N3220 6.7.10): designators, nesting and brace elision, later
   initializers overriding earlier ones (p20), unknown bounds completed by
   the list (p25), zero for whatever no initializer covers (p22), floating
   and address-constant members; and structure objects declared at file
   scope — tentatively, `extern` before their definition, and `const`. The
   bytes of every pointer-free object are dumped in hex for comparison with
   gcc's .data; pointer members are checked by comparison instead. */
int putchar(int c);

struct point {
    int x, y;
};

struct shape {
    char kind;
    struct point at[2];
    double scale;
    float weight;
    short tag;
};

union number {
    int i;
    float f;
    unsigned char bytes[4];
};

struct named {
    const char *name;
    int *slot;
    char code[4];
};

int ints[5] = {1, 2, 3};
int sparse[] = {[4] = 4, [1] = 1, 2};
int overridden[4] = {1, 2, 3, [1] = 9};
short grid[2][3] = {{1, 2}, {4}};
short flat_grid[2][3] = {1, 2, 3, 4};
unsigned char bytes[] = {255, -1, 0x80};
double reals[3] = {1.5, -0.0, 1.0 / 3};
float floats[] = {0.1f, 1e10, 7};
struct point origin;
struct point corner = {.y = 5, .x = -3};
struct point points[] = {{1, 2}, 3, 4, [3].y = 8};
struct shape shape = {'s', {{1, 2}, {3}}, 2.5, .tag = 7};
struct shape elided = {'e', 1, 2, 3, 4, 0.25, 0.5f, 9};
union number as_int = {65};
union number as_float = {.f = 1.5f};
union number as_bytes = {.bytes = {1, 2, 3, 4}};
const struct point fixed = {10, 20};
extern struct point later;
struct point tentative;
struct point tentative;
struct point both = {1, 1};

int target[4];
struct point spot;
struct named entries[] = {
    {"first", &target[1], "ab"},
    {.slot = target + 3, .code = {'x'}, .name = "second"},
    {0},
};
int *slots[] = {target, &target[2], &spot.y, (int *)&spot};
char *words[] = {"alpha", "beta"};
struct point *where = &points[2];
int *member_addr = &points[1].y;

void hex(const void *p, int n) {
    const unsigned char *b = p;
    for (int i = n - 1; i >= 0; i--) {
        putchar("0123456789abcdef"[b[i] >> 4]);
        putchar("0123456789abcdef"[b[i] & 15]);
    }
    putchar('\n');
}

int main(void) {
    static struct point local = {.x = 4};
    static long counts[3] = {[2] = 30, [0] = 10};
    static union number local_union = {.f = -2.0f};
    hex(ints, sizeof ints);
    hex(sparse, sizeof sparse);
    hex(overridden, sizeof overridden);
    hex(grid, sizeof grid);
    hex(flat_grid, sizeof flat_grid);
    hex(bytes, sizeof bytes);
    hex(reals, sizeof reals);
    hex(floats, sizeof floats);
    hex(&origin, sizeof origin);
    hex(&corner, sizeof corner);
    hex(points, sizeof points);
    hex(&shape, sizeof shape);
    hex(&elided, sizeof elided);
    hex(&as_int, sizeof as_int);
    hex(&as_float, sizeof as_float);
    hex(&as_bytes, sizeof as_bytes);
    hex(&fixed, sizeof fixed);
    hex(&later, sizeof later);
    hex(&local, sizeof local);
    hex(counts, sizeof counts);
    hex(&local_union, sizeof local_union);
    if (sizeof sparse != 5 * sizeof(int) || sizeof points != 4 * sizeof(struct point))
        return 1;
    if (entries[0].slot != &target[1] || entries[1].slot != &target[3] || entries[2].slot)
        return 2;
    if (entries[0].name[0] != 'f' || entries[1].name[1] != 'e' || entries[1].code[0] != 'x')
        return 3;
    if (slots[0] != target || slots[1] != target + 2 || slots[2] != &spot.y ||
        slots[3] != &spot.x)
        return 4;
    if (words[1][0] != 'b' || where != &points[2] || member_addr != &points[1].y)
        return 5;
    tentative = both;
    later.x += tentative.x;
    return later.x + later.y + tentative.y; /* 5 + 6 + 1 = 12 */
}

struct point later = {4, 6};
