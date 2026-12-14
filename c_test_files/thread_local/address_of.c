// Runtime address-of on _Thread_local objects, pointer arithmetic, and
// mutation through pointers.

struct Box {
    int head;
    long items[3];
};

_Thread_local int tl_a = 11;
_Thread_local int tl_b;
_Thread_local struct Box tl_box = { 5, { 100, 200, 300 } };

static void add_through_ptr(int *p, int delta) {
    *p += delta;
}

static long *box_slot(int idx) {
    return &tl_box.items[idx];
}

int main(void) {
    int *pa = &tl_a;
    int *pb = &tl_b;
    if (pa == pb) return 1;
    if (pa != &tl_a || pb != &tl_b) return 2;

    add_through_ptr(pa, 9);
    add_through_ptr(pb, 4);
    if (tl_a != 20 || tl_b != 4) return 3;

    long *p0 = &tl_box.items[0];
    long *p2 = box_slot(2);
    if (p2 - p0 != 2) return 4;
    *p2 = 333;
    if (tl_box.items[2] != 333) return 5;

    static _Thread_local int local_tl = 17;
    int *pl = &local_tl;
    *pl += 3;
    if (local_tl != 20 || pl == pa) return 6;
    return 0;
}
