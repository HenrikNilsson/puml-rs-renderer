# PlantUML Showcase for Zed

Open this file in Zed and run **`markdown: open preview`** to see every supported diagram family rendered natively.

## Sequence Diagram

```plantuml
@startuml
title Auth Flow
actor "End User" as U
participant "API Gateway" as API
database "User DB" as DB

U -> API: POST /login
API -> DB: lookup user
DB -> DB: verify hash
alt valid credentials
  DB --> API: user record
  API --> U: 200 OK (JWT)
  note right of API: token expires in 1h
else invalid password
  DB --> API: not found
  API --> U: 401 Unauthorized
end
@enduml
```

## Class Diagram

```puml
@startuml
title Domain Model
interface Repository {
  +save(entity)
  +find_by_id(id)
}
class User {
  +id: u64
  +name: String
  +rename(new_name)
}
enum Role {
  Admin
  Member
}
User ..|> Repository: implements
User --> Role: has
@enduml
```

## State Diagram

```plantuml
@startuml
title Job Lifecycle
[*] --> Queued
state "In Progress" as Running
Queued --> Running: pick up
Running --> [*]: completed
@enduml
```

## Activity Diagram

```plantuml
@startuml
title Build Pipeline
start
:Compile code;
if (Tests pass?) then (yes)
  :Publish artifact;
else (no)
  :Notify team;
endif
stop
@enduml
```

## Component Diagram

```plantuml
@startuml
title Service Topology
component Client
component API
component Worker
database Queue
Client --> API: HTTPS
API --> Queue: enqueue
Queue --> Worker: consume
@enduml
```

## Entity-Relationship (ER) Diagram

```plantuml
@startuml
title Store Schema
entity Customer {
  id: uuid
  email: text
}
entity Order {
  id: uuid
  total: cents
}
Customer ||--o{ Order: places
@enduml
```

## Mindmap

```plantuml
@startmindmap
title puml Architecture
* puml
** Core
*** DiagramTheme
*** TextStyle
*** render_to_svg
** Diagrams
*** Sequence
*** Class
*** State
*** Activity
*** Component
*** ER
*** Mindmap
*** Gantt
*** JSON/YAML
@endmindmap
```

## Gantt Chart

```plantuml
@startgantt
title Release Plan
[Design] lasts 3 days
[Implement] starts at [Design]'s end
[Implement] lasts 5 days
[Verify] starts at [Implement]'s end
[Verify] lasts 2 days
@endgantt
```

## JSON Visualization

```plantuml
@startjson
{
  "name": "puml",
  "version": "0.1.0",
  "dependencies": []
}
@endjson
```
