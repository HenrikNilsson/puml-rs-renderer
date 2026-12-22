# puml-rs Layout Stress Test

A collection of moderately large diagrams intended to exercise the layered layout engine.
The diagrams deliberately include branching, converging edges, cycles, long edges,
clusters/packages, cross-cluster relations, disconnected nodes, and labeled edges.

Open this Markdown file in Zed and use **Markdown: Open Preview**.

## 1. Class diagram — nested packages and cross-package relations

Exercises class nodes, nested clusters, inheritance, realization, composition,
aggregation, dependency, long edges, cycles, and edges crossing package boundaries.

```plantuml
@startuml
title Commerce Platform — Domain Model

package "Identity" {
  abstract class Principal {
    +id: UUID
    +created_at: Timestamp
    +authenticate()
  }

  package "Accounts" {
    class Customer {
      +email: String
      +status: AccountStatus
      +place_order()
    }
    class Administrator {
      +role: AdminRole
      +suspend_account()
    }
    enum AccountStatus {
      Pending
      Active
      Suspended
    }
  }

  interface CredentialProvider {
    +verify(secret)
    +rotate()
  }

  class Session {
    +token: String
    +expires_at: Timestamp
    +revoke()
  }

  Principal <|-- Customer : specialization
  Principal <|-- Administrator : specialization
  Principal ..|> CredentialProvider : contract
  Customer --> AccountStatus : has status
  Administrator --> AccountStatus : changes status
  Customer *-- Session : owns sessions
  Session ..> CredentialProvider : validates with
}

package "Sales" {
  class Order {
    +number: String
    +total: Money
    +submit()
    +cancel()
  }
  class OrderLine {
    +quantity: u32
    +unit_price: Money
  }
  class Quote {
    +valid_until: Date
    +accept()
  }
  class Invoice {
    +number: String
    +due_date: Date
    +mark_paid()
  }
  interface DiscountPolicy {
    +calculate(order)
  }

  Order *-- OrderLine : contains
  Order --> Quote : created from
  Order --> Invoice : billed as
  Order ..> DiscountPolicy : applies
  Quote ..> DiscountPolicy : estimates with
  Invoice ..> Order : references
}

package "Catalog" {
  class Product {
    +sku: String
    +name: String
    +price: Money
  }
  class ProductVariant {
    +code: String
    +attributes: Map
  }
  class Category {
    +name: String
  }
  class InventoryItem {
    +available: u32
    +reserved: u32
    +reserve(quantity)
  }
  interface SearchIndex {
    +index(product)
    +search(query)
  }

  Product *-- ProductVariant : variants
  Category o-- Product : groups
  Product *-- InventoryItem : stock record
  Product ..|> SearchIndex : indexed by
  ProductVariant --> InventoryItem : stocked as
}

package "Payments" {
  abstract class PaymentMethod {
    +authorize(amount)
    +capture()
  }
  class CardPayment {
    +last_four: String
  }
  class WalletPayment {
    +provider: String
  }
  class Payment {
    +amount: Money
    +state: PaymentState
    +refund()
  }
  enum PaymentState {
    Created
    Authorized
    Captured
    Refunded
    Failed
  }
  interface PaymentGateway {
    +authorize(payment)
    +refund(payment)
  }

  PaymentMethod <|-- CardPayment
  PaymentMethod <|-- WalletPayment
  Payment --> PaymentState : lifecycle
  Payment --> PaymentMethod : uses
  Payment ..> PaymentGateway : processed by
  CardPayment ..> PaymentGateway
  WalletPayment ..> PaymentGateway
}

package "Infrastructure" {
  class EventBus {
    +publish(event)
    +subscribe(handler)
  }
  class MessageBroker
  class AuditLog {
    +append(entry)
  }
  class Outbox
  interface UnitOfWork {
    +commit()
    +rollback()
  }

  EventBus --> MessageBroker : transports
  EventBus --> AuditLog : records
  Outbox --> MessageBroker : dispatches
  Outbox ..|> UnitOfWork
}

' Cross-package edges intentionally create long and boundary-spanning routes.
Customer --> Order : places
Order --> Product : contains items
Order --> InventoryItem : reserves
Order --> Payment : paid by
Payment --> Invoice : settles
Administrator --> AuditLog : actions recorded
Order ..> EventBus : emits events
Payment ..> EventBus : emits events
InventoryItem ..> EventBus : stock events
MessageBroker --> EventBus : delivers events
SearchIndex ..> Product : indexes

' A few extra links create cycles and alternate paths.
Invoice --> Customer : billed to
Customer ..> SearchIndex : browses catalog
PaymentGateway ..> AuditLog : audit trail
@enduml
```

## 2. ER diagram — dense chain with cross-links

Exercises entity sizing, many labeled cardinality edges, branching, convergence,
and longer links that span several ranks.

```plantuml
@startuml
title Commerce Platform — Persistence Model

entity Customer {
  customer_id: UUID
  email: VARCHAR
  created_at: TIMESTAMP
}
entity Address {
  address_id: UUID
  customer_id: UUID
  country: CHAR(2)
}
entity Cart {
  cart_id: UUID
  customer_id: UUID
  updated_at: TIMESTAMP
}
entity CartLine {
  cart_line_id: UUID
  cart_id: UUID
  product_id: UUID
  quantity: INT
}
entity Product {
  product_id: UUID
  category_id: UUID
  sku: VARCHAR
  price: DECIMAL
}
entity Category {
  category_id: UUID
  parent_id: UUID
  name: VARCHAR
}
entity Inventory {
  product_id: UUID
  warehouse_id: UUID
  available: INT
}
entity Warehouse {
  warehouse_id: UUID
  region: VARCHAR
}
entity Order {
  order_id: UUID
  customer_id: UUID
  address_id: UUID
  created_at: TIMESTAMP
}
entity OrderLine {
  order_line_id: UUID
  order_id: UUID
  product_id: UUID
  quantity: INT
}
entity Payment {
  payment_id: UUID
  order_id: UUID
  amount: DECIMAL
}
entity Shipment {
  shipment_id: UUID
  order_id: UUID
  warehouse_id: UUID
}
entity ShipmentEvent {
  event_id: UUID
  shipment_id: UUID
  occurred_at: TIMESTAMP
}
entity Invoice {
  invoice_id: UUID
  order_id: UUID
  payment_id: UUID
}

Customer ||--o{ Address : owns
Customer ||--o| Cart : has active
Cart ||--|{ CartLine : contains
CartLine }o--|| Product : selects
Category ||--o{ Product : classifies
Category o|--o{ Category : parent of
Product ||--o{ Inventory : stocked in
Warehouse ||--o{ Inventory : stores
Customer ||--o{ Order : places
Address ||--o{ Order : destination
Order ||--|{ OrderLine : contains
Product ||--o{ OrderLine : sold as
Order ||--o{ Payment : paid by
Order ||--o{ Shipment : fulfilled by
Warehouse ||--o{ Shipment : dispatches
Shipment ||--o{ ShipmentEvent : tracked by
Order ||--o| Invoice : billed by
Payment ||--o| Invoice : referenced by
Customer }o--o{ Product : recently viewed
@enduml
```

## 3. Component diagram — branching, fan-in, and cycles

Exercises the component/deployment graph layout with several parallel paths,
shared services, feedback links, and disconnected infrastructure.

```plantuml
@startuml
title Commerce Platform — Runtime Topology
left to right direction

actor "Customer" as Customer
actor "Operations" as Ops
component "Web Client" as Web
component "Mobile Client" as Mobile
component "API Gateway" as Gateway
component "Identity Service" as Identity
component "Catalog Service" as Catalog
component "Order Service" as Orders
component "Payment Service" as Payments
component "Inventory Service" as Inventory
component "Notification Service" as Notify
component "Reporting Service" as Reports
database "Primary DB" as DB
database "Read Replica" as Replica
queue "Event Broker" as Broker
cloud "External Payment API" as PSP

Customer --> Web : HTTPS
Customer --> Mobile : HTTPS
Ops --> Gateway : admin API
Web --> Gateway : REST
Mobile --> Gateway : REST
Gateway --> Identity : authenticate
Gateway --> Catalog : browse
Gateway --> Orders : checkout
Gateway --> Reports : dashboards
Orders --> Identity : customer context
Orders --> Catalog : price lookup
Orders --> Inventory : reserve stock
Orders --> Payments : charge
Payments --> PSP : authorize / capture
Orders --> DB : write order
Payments --> DB : write payment
Inventory --> DB : update stock
Catalog --> DB : product data
DB --> Replica : replication
Reports --> Replica : read models
Orders --> Broker : order events
Payments --> Broker : payment events
Inventory --> Broker : stock events
Broker --> Notify : consume
Broker --> Reports : consume
Notify --> Customer : email / push
Notify --> Gateway : delivery status
Reports --> Broker : report events
Identity --> DB : credentials
Identity --> Broker : security events

' Intentionally isolated node to check disconnected-component placement.
component "Legacy Importer" as Importer
Importer --> DB : batch import
@enduml
```

## 4. State diagram — composite states and cross-level transitions

Exercises nested state clusters, transitions within a composite state, and
transitions that enter or leave composite states.

```plantuml
@startuml
title Order Processing — Lifecycle

[*] --> Draft
Draft --> Validating : submit

state "Validation" as Validation {
  [*] --> CheckCustomer
  CheckCustomer --> CheckInventory : customer valid
  CheckCustomer --> Rejected : customer invalid
  CheckInventory --> CheckPricing : stock available
  CheckInventory --> Rejected : out of stock
  CheckPricing --> [*] : price accepted
  CheckPricing --> Rejected : price changed
}

Validating --> Authorizing : validation passed
Validating --> Cancelled : validation failed

state "Payment" as Payment {
  [*] --> Pending
  Pending --> Authorized : authorization approved
  Pending --> Failed : authorization declined
  Failed --> Pending : retry
  Authorized --> Capturing : capture requested
  Capturing --> Captured : capture successful
  Capturing --> Failed : capture failed
}

Authorizing --> Payment.Pending : begin payment
Payment.Captured --> Fulfilling : payment complete
Payment.Failed --> Cancelled : retries exhausted

state "Fulfilment" as Fulfilment {
  [*] --> Picking
  Picking --> Packed : items picked
  Picking --> Backordered : stock discrepancy
  Backordered --> Picking : replenished
  Packed --> Shipped : carrier collected
  Shipped --> Delivered : delivery confirmed
}

Fulfilling --> Fulfilment.Picking
Fulfilment.Delivered --> Completed
Draft --> Cancelled : customer cancels
Validating --> Cancelled : timeout
Completed --> [*]
Cancelled --> [*]
@enduml
```
