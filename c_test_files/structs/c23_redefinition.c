// std: c23
/* C23 lets a tag be redefined in the same scope with the same content
   (N3220 6.7.3.4p1); the redefinition denotes the same type. */
struct pair {
    int a;
    long b;
};

struct pair {
    int a;
    long b;
};

struct node {
    int v;
    struct node *next;
};

struct node {
    int v;
    struct node *next;
};

int main(void) {
    struct pair p;
    p.a = 2;
    p.b = 3;
    struct pair q = p;
    struct node n;
    n.v = 4;
    n.next = &n;
    return q.a + (int)q.b + n.next->v;
}
