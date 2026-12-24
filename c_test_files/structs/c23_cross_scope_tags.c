// flags: -std=c23

struct Node { struct Node *next; struct { int x; }; unsigned b : 3; int (*arr)[]; };
union Cell { int i; unsigned u; };
enum Kind { K1 = 1, K2 = 2 };
enum Fixed : unsigned { F = 4 };

static struct Node read_node(struct Node *p) { return *p; }
static int read_cell(union Cell *p) { return p->i; }
static int read_kind(enum Kind *p) { return *p; }
static int read_fixed(enum Fixed *p) { return *p; }

int main(void) {
    struct Node { struct Node *next; struct { int x; }; unsigned b : 3; int (*arr)[2]; };
    union Cell { int i; unsigned u; };
    enum Kind { K2 = 2, K1 = 1 };
    enum Fixed : unsigned { F = 4 };
    int arr[2] = {4, 5};
    struct Node node = {nullptr, {10}, 7, &arr};
    union Cell cell = {.i = 3};
    enum Kind kind = K2;
    enum Fixed fixed = F;
    struct Node copy = read_node(&node);
    extern struct Node read_node(struct Node *);
    return copy.x != 10 || copy.b != 7 || copy.next != nullptr
        || sizeof(*read_node(&node).arr) != sizeof(arr)
        || (*copy.arr)[1] != 5 || read_cell(&cell) != 3
        || read_kind(&kind) != 2 || read_fixed(&fixed) != 4;
}
