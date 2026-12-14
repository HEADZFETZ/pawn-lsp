#include <util>

/// Adds one.
stock AddOne(value)
{
    return UtilAdd(value, 1);
}

main()
{
    new Float:health = 100.0;
    AddOne(floatround(health));
}
