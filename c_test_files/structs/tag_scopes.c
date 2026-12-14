/* Tag scoping: forward declarations completed later, incomplete types used
   through pointers, inner scopes shadowing a tag, `struct S;` declaring a
   new type in an inner scope, and a tag declared inside another record's
   body landing in the enclosing scope. */
struct list;
struct list *make(void);

struct pair {
    struct list *head;
    struct inner {
        int v;
    } in;
};

struct list {
    int len;
};

struct s {
    int a;
};

int main(void) {
    struct pair p;
    struct list l;
    l.len = 3;
    p.head = &l;
    p.in.v = 4;
    struct inner i = p.in;

    struct s outer;
    outer.a = 10;
    int inner_size;
    {
        struct s {
            long x;
            long y;
        };
        struct s shadow;
        shadow.x = 1;
        shadow.y = 2;
        inner_size = sizeof shadow + (int)shadow.y;
    }
    {
        // a bare `struct s;` declares a new, distinct incomplete type here
        struct s;
        struct s *ps = 0;
        struct s {
            char c;
        };
        struct s local;
        local.c = 5;
        ps = &local;
        inner_size += ps->c + (int)sizeof(struct s);
    }
    struct s again = outer;
    return p.head->len + i.v + again.a + inner_size;
}
