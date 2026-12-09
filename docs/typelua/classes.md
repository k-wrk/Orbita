# Classes & OOP (`ob.class`)

In classic Lua, writing classes requires manual `__index` and `setmetatable` boilerplate. Orbita provides a built-in **`ob.class(base?)`** global so you can write clean, readable classes and inheritance out of the box.

---

## Defining a Class

Define an `init` method for the constructor and regular `:method()` functions on the class table:

```lua
local Account = ob.class()

function Account:init(owner: string, balance: number?)
    self.owner = owner
    self.balance = balance or 0
end

function Account:deposit(amount: number)
    self.balance += amount
end

function Account:summary(): string
    return `{self.owner}: ${self.balance}`
end

-- Both `.new(...)` and callable `Account(...)` work:
local acc = Account.new("Ada", 100)
acc:deposit(50)
print(acc:summary()) -- Ada: $150
```

---

## Single Inheritance

Pass a parent class to `ob.class(Parent)` to inherit all methods and override selectively:

```lua
local SavingsAccount = ob.class(Account)

function SavingsAccount:init(owner: string, balance: number?, rate: number?)
    Account.init(self, owner, balance)
    self.rate = rate or 0.05
end

function SavingsAccount:apply_interest()
    self.balance = self.balance * (1 + self.rate)
end

local sav = SavingsAccount("Grace", 200, 0.10)
sav:apply_interest()
print(sav:summary()) -- Grace: $220
```

---

## When to Use `ob.class` vs Plain Tables

- Use **plain tables** (and `type` aliases) for DTOs, database rows, JSON responses, and simple stateless modules (`local M = {}`).
- Use **`ob.class`** for stateful services, domain entities, custom clients, or polymorphic strategies where shared behavior and inheritance shine.

---

**Previous:** [← Type System](type-system.md) · **Next:** [Error Handling →](error-handling.md)
