/* A self-referential struct: a linked list built from local nodes and from
   heap nodes, walked and reversed through `->`. */
void *malloc(unsigned long);
void free(void *);

struct node {
    int val;
    struct node *next;
};

static_assert(sizeof(struct node) == 16);

int sum(struct node *n) {
    int s = 0;
    for (; n; n = n->next)
        s += n->val;
    return s;
}

struct node *reverse(struct node *n) {
    struct node *prev = 0;
    while (n) {
        struct node *next = n->next;
        n->next = prev;
        prev = n;
        n = next;
    }
    return prev;
}

int main(void) {
    struct node c;
    struct node b;
    struct node a;
    a.val = 1;
    a.next = &b;
    b.val = 2;
    b.next = &c;
    c.val = 3;
    c.next = 0;
    if (sum(&a) != 6)
        return 1;

    struct node *head = 0;
    for (int i = 1; i <= 10; i++) {
        struct node *n = malloc(sizeof *n);
        n->val = i;
        n->next = head;
        head = n;
    }
    if (head->val != 10 || sum(head) != 55)
        return 2;
    head = reverse(head);
    if (head->val != 1 || head->next->next->val != 3)
        return 3;
    while (head) {
        struct node *next = head->next;
        free(head);
        head = next;
    }
    struct node *r = reverse(&a);
    return r->val * 10 + r->next->val + (a.next == 0);
}
