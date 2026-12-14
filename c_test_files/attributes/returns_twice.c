__attribute__((returns_twice)) static int checkpoint(int value);

static int checkpoint(int value)
{
    return value + 1;
}

int main(void)
{
    return checkpoint(5) != 6;
}
