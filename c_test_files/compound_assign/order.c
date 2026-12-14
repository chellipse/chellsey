// Evaluation order inside assignments, as gcc implements it (the C
// standard leaves these orders unsequenced): a compound assignment runs
// its right operand first, then resolves the left address, then loads the
// left value; a plain assignment resolves the left address first.

static int word[1] = {2};
static int bump_word(void) {
    word[0] |= 128;
    return 1;
}

static int logbuf[8];
static int nlog;
static void note(int c) {
    logbuf[nlog++] = c;
}

static int cell[2] = {10, 20};
static int *cell_ptr(void) {
    note('P');
    return &cell[1];
}
static int five_and_set(void) {
    note('G');
    cell[1] = 100;
    return 5;
}

static int items[4] = {1, 2, 3, 4};
static int at;
static int ten_seen_at(void) {
    return at == 1 ? 10 : 1000;
}
static int jump_at_and_ten(void) {
    at = 3;
    return 10;
}
static int plain_value(void) {
    note('p');
    at = 2;
    return 10;
}
static int *item_ptr(void) {
    note('q');
    return &items[1];
}

static int *cursor;
static int span[4] = {5, 6, 7, 8};
static int move_cursor(void) {
    cursor = &span[2];
    return 1;
}

static double real = 1.5;
static double plus_two(void) {
    real = 10.0;
    return 2;
}

struct S {
    int v;
};
static struct S pair[2] = {{1}, {2}};
static int slot;
static struct S make_pair(void) {
    struct S made;
    made.v = slot == 2 ? 99 : 1;
    slot = 0;
    return made;
}

int main(void) {
    // The right operand's write to the target is seen by the load.
    word[0] |= bump_word();
    if (word[0] != 131) return 1;

    // The right operand runs before the subscript increments `at`.
    at = 1;
    items[at++] += ten_seen_at();
    if (items[1] != 12 || at != 2) return 2;

    // The right operand runs before the address function, and its write
    // to *cell_ptr() is seen by the load.
    *cell_ptr() += five_and_set();
    if (cell[1] != 105) return 3;
    if (nlog != 2 || logbuf[0] != 'G' || logbuf[1] != 'P') return 4;

    // The right operand runs before the subscript is read.
    at = 1;
    for (int k = 0; k < 4; k++) items[k] = k + 1;
    items[at] += jump_at_and_ten();
    if (items[3] != 14 || items[1] != 2 || at != 3) return 5;

    // Pointer compound assignment loads the cursor after the right
    // operand moves it.
    cursor = &span[0];
    cursor += move_cursor();
    if (cursor != &span[3]) return 6;

    // Floating compound assignment likewise.
    real += plus_two();
    if (real != 12.0) return 7;

    // Plain assignment resolves the address first: the subscript's
    // increment happens before the right operand runs.
    at = 1;
    nlog = 0;
    items[at++] = plain_value();
    if (items[1] != 10 || at != 2) return 8;
    *item_ptr() = plain_value();
    if (items[1] != 10) return 9;
    if (nlog != 3 || logbuf[0] != 'p' || logbuf[1] != 'q' || logbuf[2] != 'p') return 10;

    // Aggregate plain assignment resolves its address first too.
    slot = 1;
    pair[slot++] = make_pair();
    if (pair[1].v != 99 || slot != 0) return 11;

    // Increment and decrement keep their usual meaning.
    int counter = 5;
    if (counter++ != 5 || counter != 6) return 12;
    if (++counter != 7 || --counter != 6 || counter-- != 6) return 13;

    return 0;
}
