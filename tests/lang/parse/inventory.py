"""A longer program in the common subset of Tern and Python."""

import heapq
import json
from collections import Counter, defaultdict, deque
from dataclasses import dataclass, field
from enum import Enum, auto


class Rarity(Enum):
    COMMON = auto()
    RARE = auto()


@dataclass
class Item:
    name: str
    weight: float = 1.0
    rarity: Rarity = Rarity.COMMON
    tags: list = field(default_factory=list)

    def __lt__(self, other):
        return (self.weight, self.name) < (other.weight, other.name)


class InventoryFull(Exception):
    def __init__(self, item, limit):
        super().__init__(f"no room for {item.name!r} (limit {limit:.1f} kg)")
        self.item = item


class Inventory:
    def __init__(self, limit=30.0):
        self._items = []
        self.limit = limit
        self.history = deque(maxlen=5)

    def __len__(self):
        return len(self._items)

    def __contains__(self, name):
        return any(item.name == name for item in self._items)

    @property
    def weight(self):
        return sum(item.weight for item in self._items)

    def add(self, *items, check=True):
        for item in items:
            if check and self.weight + item.weight > self.limit:
                raise InventoryFull(item, self.limit)
            heapq.heappush(self._items, item)
            self.history.append(("add", item.name))

    def drop(self, name):
        for i, item in enumerate(self._items):
            if item.name == name:
                del self._items[i]
                break
        else:
            raise KeyError(name)
        heapq.heapify(self._items)

    def by_rarity(self):
        groups = defaultdict(list)
        for item in sorted(self._items, key=lambda it: it.name, reverse=False):
            groups[item.rarity].append(item)
        return {rarity: names for rarity, names in groups.items()}

    def walk(self):
        stack = list(self._items)
        while stack:
            yield stack.pop()


def neighbours(x, y, width, height):
    for dx, dy in ((-1, 0), (1, 0), (0, -1), (0, 1)):
        nx, ny = x + dx, y + dy
        if 0 <= nx < width and 0 <= ny < height:
            yield nx, ny


def shortest_path(grid, start, goal):
    height, width = len(grid), len(grid[0])
    frontier = [(0, start)]
    best = {start: 0}
    while frontier:
        cost, (x, y) = heapq.heappop(frontier)
        if (x, y) == goal:
            return cost
        for nx, ny in neighbours(x, y, width, height):
            if grid[ny][nx] != "#" and cost + 1 < best.get((nx, ny), 1 << 30):
                best[nx, ny] = cost + 1
                heapq.heappush(frontier, (cost + 1, (nx, ny)))
    return None


def main():
    bag = Inventory(limit=10)
    bag.add(Item("rope", 2.5), Item("torch", 1.0, tags=["light"]))
    try:
        bag.add(Item("anvil", 50))
    except InventoryFull as error:
        print(error, file=None)
    else:
        print("fits")
    finally:
        print(f"{len(bag)} items, {bag.weight:>6.2f} kg")

    counts = Counter(item.name[0] for item in bag.walk())
    print(json.dumps(dict(counts), sort_keys=True, indent=2))

    grid = [
        "....#...",
        ".##.#.#.",
        "........",
    ]
    print(shortest_path(grid, (0, 0), (7, 2)))
    with open("save.json", "w") as handle:
        json.dump({"items": [item.name for item in bag.walk()]}, handle)

    values = [*range(5), *reversed(range(5))]
    head, *body, tail = values
    print(head, body[::-1], tail, values[1:-1:2], {**{"a": 1}, "b": 2})


if __name__ == "__main__":
    main()
