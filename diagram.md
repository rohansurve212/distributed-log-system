Generator (Days 1-2)              Collector (Days 3-4)
                ─────────────────────             ──────────────────────
                                                  
  LogGenerator ──► LogEntry ──► to_apache_combined() ──► access.log (file on disk)
                   (common)                                    │
                                                               │ (filesystem events)
                                                               ▼
                                                     ┌─── FileWatcher (notify) 
                                                     │         │
                                                     │    ┌────▼─────┐
                                                     │    │TailedFile│──► read_new_lines()
                                                     │    │ • offset │        │
                                                     │    │ • inode  │        │
                                                     │    └──────────┘        │
                                                     │         │              ▼
                                                     │    ┌────▼──────┐   Lines emitted
                                                     │    │OffsetTrack│   via callback
                                                     │    │ • flush() │   (currently: println!)
                                                     │    └───────────┘
                                                     │
                                                     └─── checkpoint.json (on disk)