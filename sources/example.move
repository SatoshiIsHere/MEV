module example::example {
    use sui::coin::{Self, Coin, TreasuryCap};

    public struct EXAMPLE has drop {}

    fun init(witness: EXAMPLE, ctx: &mut sui::tx_context::TxContext) {
        let (treasury, metadata) = coin::create_currency(
            witness, 
            9, 
            b"Example Token", 
            b"EXT", 
            b"Example Token for Test", 
            option::none(), 
            ctx
        );
        
        sui::transfer::public_freeze_object(metadata);
        sui::transfer::public_transfer(treasury, ctx.sender());
    }

    public fun mint(cap: &mut TreasuryCap<EXAMPLE>, value: u64, ctx: &mut sui::tx_context::TxContext): Coin<EXAMPLE> {
        coin::mint(cap, value, ctx)
    }

    public fun mint_and_transfer(cap: &mut TreasuryCap<EXAMPLE>, amount: u64, recipient: address, ctx: &mut sui::tx_context::TxContext) {
        sui::transfer::public_transfer(coin::mint(cap, amount, ctx), recipient);
    }

    public fun burn(cap: &mut TreasuryCap<EXAMPLE>, coin: Coin<EXAMPLE>) {
        coin::burn(cap, coin);
    }

    public fun transfer(coin: &mut Coin<EXAMPLE>, recipient: address, amount: u64, ctx: &mut sui::tx_context::TxContext) {
        let transfer_coin = coin::split(coin, amount, ctx);
        sui::transfer::public_transfer(transfer_coin, recipient);
    }

    public fun balance(coin: &Coin<EXAMPLE>): u64 {
        coin::value(coin)
    }

    public fun total_supply(cap: &TreasuryCap<EXAMPLE>): u64 {
        coin::total_supply(cap)
    }
}