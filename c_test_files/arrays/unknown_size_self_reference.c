/* An array of unknown size is in scope in its own initializer
   (C17 6.2.1p7), with its still-incomplete type: its address and its
   decayed element pointer may be taken there, and the initializer then
   completes the bound (6.7.9p22). */

struct node { struct node *next; int v; };

int main(void) {
    void *self[] = { &self, self, &self[1], 0 };
    if (sizeof self != 4 * sizeof(void *)) return 1;
    if (self[0] != (void *)&self || self[1] != (void *)self) return 2;
    if (self[2] != (void *)&self[1]) return 3;

    int *ring[] = { 0, (int *)ring, [5] = (int *)&ring[5] };
    if (sizeof ring / sizeof ring[0] != 6) return 4;
    if (ring[1] != (int *)ring || ring[5] != (int *)&ring[5] || ring[3]) return 5;

    struct node list[] = { { &list[1], 1 }, { &list[2], 2 }, { 0, 3 } };
    int sum = 0;
    for (struct node *n = list; n; n = n->next) sum += n->v;
    if (sum != 6 || sizeof list / sizeof list[0] != 3) return 6;

    static const char *names[] = { "a", (const char *)names, "c" };
    if (names[1] != (const char *)names || names[2][0] != 'c') return 7;

    /* an outer object of the same name is hidden by the declarator */
    void *a[] = { 0 };
    {
        void *a[] = { a, a, a };
        if (sizeof a != 3 * sizeof(void *) || a[0] != (void *)a) return 8;
    }
    return a[0] != 0;
}
