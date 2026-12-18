#[derive(Clone, Debug)]
pub struct CircularRingBuffer<T> {
    buf: Vec<T>,
    capacity: usize,
    next_write: usize,
}

impl<T: Clone> CircularRingBuffer<T> {
    pub fn new(capacity: usize) -> Self {
        let cap = capacity.max(1);
        Self {
            buf: Vec::with_capacity(cap),
            capacity: cap,
            next_write: 0,
        }
    }

    pub fn push(&mut self, item: T) {
        if self.buf.len() < self.capacity {
            self.buf.push(item);
            self.next_write = self.buf.len() % self.capacity;
            return;
        }
        self.buf[self.next_write] = item;
        self.next_write = (self.next_write + 1) % self.capacity;
    }

    pub fn clear(&mut self) {
        self.buf.clear();
        self.next_write = 0;
    }

    pub fn len(&self) -> usize {
        self.buf.len()
    }

    pub fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }

    pub fn iter_oldest_first(&self) -> impl Iterator<Item = &T> {
        let start = if self.buf.len() < self.capacity {
            0
        } else {
            self.next_write
        };
        let (tail, head) = self.buf.split_at(start);
        head.iter().chain(tail.iter())
    }

    pub fn iter_newest_first(&self) -> Vec<&T> {
        let mut items: Vec<&T> = self.iter_oldest_first().collect();
        items.reverse();
        items
    }
}
