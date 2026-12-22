// std: gnu17
typedef struct { int v; } T;

extern int old(T *, int *) __asm__("read_value");
extern long different_return(const T *, int *) __asm__("read_value");
extern int different_count(const T *) __asm__("read_value");
extern int redirected(const T *, int *) __asm__("read_value");
extern int read_value(const T *, int *);
static int (*saved)(const T *, int *) = redirected;

int read_value(const T *p, int *out) {
    *out = p->v;
    return p->v + 1;
}

static int renamed(void);
static int call_renamed(void) { return renamed(); }
static int renamed(void) __asm__("renamed_symbol");
static int renamed(void) { return sizeof(__func__) == sizeof("renamed"); }

int main(void) {
    T value = {41};
    const T *p = &value;
    int out = 0;
    _Static_assert(_Generic(&old, int (*)(T *, int *): 1, default: 0), "old prototype");
    _Static_assert(sizeof(old(&value, &out)) == sizeof(int), "old return type");
    _Static_assert(sizeof(different_return(p, &out)) == sizeof(long), "redirect return type");
    _Static_assert(sizeof(different_count(p)) == sizeof(int), "redirect parameter count");
    if (read_value(p, &out) != 42 || out != 41) return 1;
    if (redirected(p, &out) != 42 || out != 41) return 2;
    if (saved(p, &out) != 42 || out != 41) return 3;
    if (!call_renamed()) return 4;
    return 0;
}
