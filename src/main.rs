use anyhow::Result;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json;
use std::time::Duration;
use sui_sdk::SuiClientBuilder;
use sui_types::base_types::{TransactionDigest, ObjectID, SuiAddress, SequenceNumber, ObjectDigest};
use sui_types::{Identifier};
use sui_types::transaction::{TransactionData, ObjectArg};
use sui_json_rpc_types::SuiTransactionBlockEffectsAPI;
use sui_types::programmable_transaction_builder::ProgrammableTransactionBuilder;
use sui_json_rpc_types::{
    SuiTransactionBlockResponseQuery, SuiTransactionBlockDataAPI,
    SuiCommand
};
use tokio::time::{sleep, timeout};
use tokio_tungstenite::{connect_async, tungstenite::protocol::Message};
use futures_util::{SinkExt, StreamExt};
use url::Url;

const NBTC_SWAP_PACKAGE_ID: &str = "0xac799dd8708c2882fcbe2191cfb27bdc9f7654d997ffaa9b530009349f698f3b";
const NBTC_MODULE: &str = "nbtc_swap";
const NBTC_BUY_FUNCTION: &str = "buy_nbtc";
const NBTC_SELL_FUNCTION: &str = "sell_nbtc";

const MIN_SANDWICH_AMOUNT: u64 = 5_000_000_000;
const MIN_PRICE_IMPACT_THRESHOLD: f64 = 0.00000001;
const SANDWICH_PRICE_IMPACT_THRESHOLD: f64 = 0.003;

const GAS_PRICE_BUMP: u64 = 1000;
const SANDWICH_GAS_PRICE_BUMP: u64 = 2000;
const ARBITRAGE_PROFIT_MULTIPLIER: f64 = 0.3;

const SANDWICH_PROFIT_MULTIPLIER: f64 = 0.15;

const GAS_BUDGET: u64 = 100_000_000;
const GAS_PRICE: u64 = 1000;
const NBTC_POOL_SHARED_VERSION: u64 = 460376361;
const NBTC_POOL_ID: &str = "0x148a3a004f19aeea0b5df7ffc82a23935ff6cccca433e8e9c14c0f55595425e8";

const SUI_RPC_URL: &str = "https://fullnode.testnet.sui.io:443";
const SUI_WS_URL: &str = "wss://fullnode.testnet.sui.io:443";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct MEVOpportunity {
    opportunity_type: String,
    profit_estimate: u64,
    gas_price: u64,
    target_tx: TransactionDigest,
    swap_info: CetusSwapInfo,
    timestamp: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CetusSwapInfo {
    pool_id: ObjectID,
    amount_in: u64,
    amount_out_min: u64,
    is_a_to_b: bool,
    sqrt_price_limit: u128,
}

#[derive(Clone)]
struct CetusMEVBot {
    sui_client: sui_sdk::SuiClient,
    sender: SuiAddress,
    active: bool,
    profit_threshold: u64,
    max_gas_price: u64,
    opportunities_found: u64,
    opportunities_executed: u64,
    mempool_active: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PendingTransaction {
    digest: String,
    gas_price: u64,
    timestamp: DateTime<Utc>,
    swap_info: Option<CetusSwapInfo>,
}

impl CetusMEVBot {
    async fn new(rpc_url: &str, profit_threshold: u64, max_gas_price: u64, sender: SuiAddress) -> Result<Self> {
        let sui_client = SuiClientBuilder::default()
            .build(rpc_url)
            .await?;
        
        
        Ok(CetusMEVBot {
            sui_client,
            sender,
            active: true,
            profit_threshold,
            max_gas_price,
            opportunities_found: 0,
            opportunities_executed: 0,
            mempool_active: true,
        })
    }


    async fn monitor_realtime_transactions(&mut self) -> Result<()> {        
        loop {
            if !self.active || !self.mempool_active {
                break;
            }

            match self.scan_pending_transactions().await {
                Ok(pending_txs) => {
                    for pending_tx in pending_txs {
                        if let Some(opportunity) = self.analyze_pending_transaction(&pending_tx).await? {
                            self.opportunities_found += 1;
                            
                            match self.execute_mev_immediately(&opportunity).await {
                                Ok(_) => {
                                    self.opportunities_executed += 1;
                                }
                                Err(_e) => {
                                }
                            }
                        }
                    }
                }
                Err(_e) => {
                    sleep(Duration::from_millis(1000)).await;
                }
            }

            sleep(Duration::from_millis(50)).await;
        }
        
        Ok(())
    }


    async fn scan_pending_transactions(&self) -> Result<Vec<PendingTransaction>> {
        let mut pending_txs = Vec::new();
        
        let ws_url = SUI_WS_URL;
        let url = Url::parse(ws_url)?;
        
        match connect_async(url).await {
            Ok((ws_stream, _)) => {
                let (mut write, mut read) = ws_stream.split();
                
                let subscribe_msg = serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "sui_subscribeTransactionBlocks",
                    "params": [{}]
                });
                
                write.send(Message::Text(subscribe_msg.to_string())).await?;
                
                let timeout_duration = Duration::from_secs(1);
                let start_time = std::time::Instant::now();
                
                while start_time.elapsed() < timeout_duration {
                    if let Some(msg) = read.next().await {
                        match msg? {
                            Message::Text(text) => {
                                if let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&text) {
                                    if let Some(result) = parsed.get("result") {
                                        if let Some(tx_data) = result.get("transaction") {
                                            if let Some(transaction) = self.parse_websocket_transaction(tx_data).await? {
                                                if let Some(swap_info) = self.extract_cetus_swap(&transaction).await? {
                                                    let pending_tx = PendingTransaction {
                                                        digest: result.get("digest").and_then(|d| d.as_str()).unwrap_or("").to_string(),
                                                        gas_price: transaction.data.gas_data().price,
                                                        timestamp: Utc::now(),
                                                        swap_info: Some(swap_info),
                                                    };
                                                    pending_txs.push(pending_tx);
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
            Err(_) => {
                let query = SuiTransactionBlockResponseQuery::default();
                let transactions = self.sui_client
                    .read_api()
                    .query_transaction_blocks(
                        query,
                        None,
                        Some(5),
                        true,
                    )
                    .await?;

                for tx in transactions.data {
                    if let Some(transaction) = &tx.transaction {
                        if let Some(swap_info) = self.extract_cetus_swap(transaction).await? {
                            let tx_timestamp = tx.timestamp_ms.unwrap_or(0) as i64;
                            let now_timestamp = Utc::now().timestamp_millis();
                            
                            if now_timestamp - tx_timestamp < 3000 {
                                let pending_tx = PendingTransaction {
                                    digest: tx.digest.to_string(),
                                    gas_price: transaction.data.gas_data().price,
                                    timestamp: Utc::now(),
                                    swap_info: Some(swap_info),
                                };
                                pending_txs.push(pending_tx);
                            }
                        }
                    }
                }
            }
        }
        
        Ok(pending_txs)
    }

    async fn parse_websocket_transaction(&self, tx_data: &serde_json::Value) -> Result<Option<sui_json_rpc_types::SuiTransactionBlock>> {
        match serde_json::from_value(tx_data.clone()) {
            Ok(transaction) => Ok(Some(transaction)),
            Err(_) => Ok(None),
        }
    }

    async fn analyze_pending_transaction(&self, pending_tx: &PendingTransaction) -> Result<Option<MEVOpportunity>> {
        if let Some(swap_info) = &pending_tx.swap_info {
            if let Some(arb_profit) = self.analyze_cetus_arbitrage(swap_info).await? {
                if arb_profit > self.profit_threshold {
                    return Ok(Some(MEVOpportunity {
                        opportunity_type: "MEMPOOL_ARBITRAGE".to_string(),
                        profit_estimate: arb_profit,
                        gas_price: pending_tx.gas_price,
                        target_tx: pending_tx.digest.parse()?,
                        swap_info: swap_info.clone(),
                        timestamp: pending_tx.timestamp,
                    }));
                }
            }

            if swap_info.amount_in >= MIN_SANDWICH_AMOUNT {
                if let Some(sandwich_profit) = self.analyze_cetus_sandwich(swap_info).await? {
                    if sandwich_profit > self.profit_threshold {
                        return Ok(Some(MEVOpportunity {
                            opportunity_type: "MEMPOOL_SANDWICH".to_string(),
                            profit_estimate: sandwich_profit,
                            gas_price: pending_tx.gas_price,
                            target_tx: pending_tx.digest.parse()?,
                            swap_info: swap_info.clone(),
                            timestamp: pending_tx.timestamp,
                        }));
                    }
                }
            }
        }
        
        Ok(None)
    }

    async fn execute_mev_immediately(&self, opportunity: &MEVOpportunity) -> Result<()> {
        let gas_price = match opportunity.opportunity_type.as_str() {
            "MEMPOOL_ARBITRAGE" => opportunity.gas_price + GAS_PRICE_BUMP,
            "MEMPOOL_SANDWICH" => opportunity.gas_price + SANDWICH_GAS_PRICE_BUMP,
            _ => return Err(anyhow::anyhow!("Unknown opportunity type: {}", opportunity.opportunity_type)),
        };
        
        if gas_price > self.max_gas_price {
            return Err(anyhow::anyhow!("Gas price {} exceeds maximum {}", gas_price, self.max_gas_price));
        }
        
        match opportunity.opportunity_type.as_str() {
            "MEMPOOL_ARBITRAGE" => {
                self.execute_cetus_arbitrage(opportunity).await?;
            }
            "MEMPOOL_SANDWICH" => {
                self.execute_cetus_sandwich(opportunity).await?;
            }
            _ => unreachable!(),
        }
        
        Ok(())
    }


    async fn extract_cetus_swap(&self, transaction: &sui_json_rpc_types::SuiTransactionBlock) -> Result<Option<CetusSwapInfo>> {
        match &transaction.data {
            sui_json_rpc_types::SuiTransactionBlockData::V1(data) => {
                if let sui_json_rpc_types::SuiTransactionBlockKind::ProgrammableTransaction(pt) = &data.transaction {
                    for command in &pt.commands {
                        if let SuiCommand::MoveCall(move_call) = command {
                            let package_id = move_call.package.to_string();
                            
                            if package_id == NBTC_SWAP_PACKAGE_ID {
                                let module = &move_call.module;
                                let function = &move_call.function;
                                
                                if module == NBTC_MODULE && (function == NBTC_BUY_FUNCTION || function == NBTC_SELL_FUNCTION) {
                                    return Ok(self.parse_cetus_swap_from_move_call(move_call, function, data, &pt.inputs).await?);
                                }
                            }
                        }
                    }
                }
            }
        }
        
        Ok(None)
    }

    async fn parse_cetus_swap_from_move_call(
        &self, 
        move_call: &sui_json_rpc_types::SuiProgrammableMoveCall, 
        function: &str,
        _data: &sui_json_rpc_types::SuiTransactionBlockDataV1,
        inputs: &[sui_json_rpc_types::SuiCallArg]
    ) -> Result<Option<CetusSwapInfo>> {
        
        if move_call.arguments.len() >= 4 {
            let pool_id = self.extract_pool_id_from_argument(&move_call.arguments[0], inputs)?;
            
            let target_pool_id = NBTC_POOL_ID;
            
            if pool_id.to_string() != target_pool_id {
                return Ok(None);
            }

            let amount_in = self.extract_amount_from_argument(&move_call.arguments[1], inputs)?;
            let amount_out_min = self.extract_amount_from_argument(&move_call.arguments[2], inputs)?;
            let sqrt_price_limit = self.extract_sqrt_price_from_argument(&move_call.arguments[3], inputs)?;
            
            
            return Ok(Some(CetusSwapInfo {
                pool_id,
                amount_in,
                amount_out_min,
                is_a_to_b: function == NBTC_BUY_FUNCTION,
                sqrt_price_limit,
            }));
        }
        
        Ok(None)
    }

    fn extract_pool_id_from_argument(&self, arg: &sui_json_rpc_types::SuiArgument, inputs: &[sui_json_rpc_types::SuiCallArg]) -> Result<ObjectID> {
        match arg {
            sui_json_rpc_types::SuiArgument::Input(idx) => {
                if let Some(input) = inputs.get(*idx as usize) {
                    match input {
                        sui_json_rpc_types::SuiCallArg::Object(obj_arg) => {
                            match obj_arg {
                                sui_json_rpc_types::SuiObjectArg::ImmOrOwnedObject { object_id, .. } => {
                                    Ok(*object_id)
                                }
                                sui_json_rpc_types::SuiObjectArg::SharedObject { object_id, .. } => {
                                    Ok(*object_id)
                                }
                                _ => Err(anyhow::anyhow!("Invalid object argument"))
                            }
                        }
                        _ => Err(anyhow::anyhow!("Expected object argument"))
                    }
                } else {
                    Err(anyhow::anyhow!("Input index out of bounds"))
                }
            }
            _ => Err(anyhow::anyhow!("Expected input argument for pool"))
        }
    }

    fn extract_amount_from_argument(&self, arg: &sui_json_rpc_types::SuiArgument, inputs: &[sui_json_rpc_types::SuiCallArg]) -> Result<u64> {
        match arg {
            sui_json_rpc_types::SuiArgument::Input(idx) => {
                if let Some(input) = inputs.get(*idx as usize) {
                    match input {
                        sui_json_rpc_types::SuiCallArg::Pure(pure_value) => {
                            match serde_json::to_vec(pure_value) {
                                Ok(bytes) if bytes.len() >= 8 => {
                                    let mut array = [0u8; 8];
                                    array.copy_from_slice(&bytes[..8]);
                                    Ok(u64::from_le_bytes(array))
                                }
                                Ok(bytes) => Err(anyhow::anyhow!("Invalid u64 bytes length: {}", bytes.len())),
                                Err(e) => Err(anyhow::anyhow!("Failed to serialize SuiPureValue: {}", e))
                            }
                        }
                        _ => Err(anyhow::anyhow!("Expected pure argument for amount"))
                    }
                } else {
                    Err(anyhow::anyhow!("Input index out of bounds"))
                }
            }
            _ => Err(anyhow::anyhow!("Expected input argument for amount"))
        }
    }

    fn extract_sqrt_price_from_argument(&self, arg: &sui_json_rpc_types::SuiArgument, inputs: &[sui_json_rpc_types::SuiCallArg]) -> Result<u128> {
        match arg {
            sui_json_rpc_types::SuiArgument::Input(idx) => {
                if let Some(input) = inputs.get(*idx as usize) {
                    match input {
                        sui_json_rpc_types::SuiCallArg::Pure(pure_value) => {
                            match serde_json::to_vec(pure_value) {
                                Ok(bytes) if bytes.len() >= 16 => {
                                    let mut array = [0u8; 16];
                                    array.copy_from_slice(&bytes[..16]);
                                    Ok(u128::from_le_bytes(array))
                                }
                                Ok(bytes) => Err(anyhow::anyhow!("Invalid u128 bytes length: {}", bytes.len())),
                                Err(e) => Err(anyhow::anyhow!("Failed to serialize SuiPureValue: {}", e))
                            }
                        }
                        _ => Err(anyhow::anyhow!("Expected pure argument for sqrt price"))
                    }
                } else {
                    Err(anyhow::anyhow!("Input index out of bounds"))
                }
            }
            _ => Err(anyhow::anyhow!("Expected input argument for sqrt price"))
        }
    }

    async fn analyze_cetus_arbitrage(&self, swap: &CetusSwapInfo) -> Result<Option<u64>> {
        
        let pool_reserves = self.get_cetus_pool_reserves().await?;
        let (reserve_a, reserve_b) = pool_reserves;
        
        let _current_price = reserve_b as f64 / reserve_a as f64;
        let price_impact = if swap.is_a_to_b {
            swap.amount_in as f64 / (reserve_a as f64 + swap.amount_in as f64)
        } else {
            swap.amount_in as f64 / (reserve_b as f64 + swap.amount_in as f64)
        };
        
        if price_impact > MIN_PRICE_IMPACT_THRESHOLD {
            let potential_profit = (swap.amount_in as f64 * price_impact * ARBITRAGE_PROFIT_MULTIPLIER) as u64;
            
            if potential_profit > 0 {
                return Ok(Some(potential_profit));
            }
        }
        
        Ok(None)
    }

    async fn analyze_cetus_sandwich(&self, swap: &CetusSwapInfo) -> Result<Option<u64>> {
        if swap.amount_in >= MIN_SANDWICH_AMOUNT {
            let price_impact = self.calculate_cetus_price_impact(swap).await?;
            
            if price_impact > SANDWICH_PRICE_IMPACT_THRESHOLD {
                let sandwich_profit = (swap.amount_in as f64 * price_impact * SANDWICH_PROFIT_MULTIPLIER) as u64;
                
                
                return Ok(Some(sandwich_profit));
            }
        }
        
        Ok(None)
    }

    async fn calculate_cetus_price_impact(&self, swap: &CetusSwapInfo) -> Result<f64> {
        let pool_reserves = self.get_cetus_pool_reserves().await?;
        let (reserve_a, reserve_b) = pool_reserves;
        
        let price_impact = if swap.is_a_to_b {
            swap.amount_in as f64 / (reserve_a as f64 + swap.amount_in as f64)
        } else {
            swap.amount_in as f64 / (reserve_b as f64 + swap.amount_in as f64)
        };
        
        Ok(price_impact)
    }

    async fn get_cetus_pool_reserves(&self) -> Result<(u64, u64)> {
        let pool_id = NBTC_POOL_ID;
        
        let pool_object = self.sui_client
            .read_api()
            .get_object_with_options(
                pool_id.parse()?,
                sui_json_rpc_types::SuiObjectDataOptions::full_content(),
            )
            .await?;

        if let Some(object_data) = pool_object.data {
            if let Some(content) = object_data.content {
                match content {
                    sui_json_rpc_types::SuiParsedData::MoveObject(move_object) => {
                        if let sui_json_rpc_types::SuiMoveStruct::WithFields(fields) = &move_object.fields {
                            let sui_balance = self.extract_field_value(fields, "sui_balance")?;
                            let nbtc_balance = self.extract_field_value(fields, "nbtc_balance")?;
                            
                            return Ok((sui_balance, nbtc_balance));
                        }
                    }
                    _ => {}
                }
            }
        }
        
        Err(anyhow::anyhow!("Failed to get pool reserves"))
    }

    fn extract_field_value(&self, fields: &std::collections::BTreeMap<String, sui_json_rpc_types::SuiMoveValue>, field_name: &str) -> Result<u64> {
        fields.get(field_name)
            .and_then(|v| match v {
                sui_json_rpc_types::SuiMoveValue::Number(n) => Some(*n as u64),
                sui_json_rpc_types::SuiMoveValue::String(s) => s.parse().ok(),
                _ => None
            })
            .ok_or_else(|| anyhow::anyhow!("Missing or invalid field: {}", field_name))
    }


    async fn execute_cetus_arbitrage(&self, opportunity: &MEVOpportunity) -> Result<()> {
        let swap = &opportunity.swap_info;
        
        
        let function_name = if swap.is_a_to_b {
            NBTC_BUY_FUNCTION
        } else {
            NBTC_SELL_FUNCTION
        };
        
        
        
        match self.build_and_execute_swap_transaction(
            NBTC_SWAP_PACKAGE_ID,
            NBTC_MODULE,
            function_name,
            &swap.pool_id,
            swap.amount_in,
            swap.amount_out_min,
            swap.sqrt_price_limit,
            opportunity.gas_price,
            self.sender
        ).await {
            Ok(tx_digest) => {
                println!("Arbitrage executed: {}", tx_digest);
            }
            Err(e) => {
                return Err(e);
            }
        }
        
        Ok(())
    }

    async fn execute_cetus_sandwich(&self, opportunity: &MEVOpportunity) -> Result<()> {
        let swap = &opportunity.swap_info;
        let front_amount = swap.amount_in / 10;
        
        
        
        
        match self.execute_sandwich_transactions(
            &swap.pool_id,
            front_amount,
            swap.amount_in,
            opportunity.gas_price
        ).await {
            Ok((front_digest, back_digest)) => {
                println!("Sandwich executed: front={}, back={}", front_digest, back_digest);
            }
            Err(e) => {
                return Err(e);
            }
        }
        
        Ok(())
    }

    async fn build_and_execute_swap_transaction(
        &self,
        package_id: &str,
        module: &str,
        function: &str,
        pool_id: &ObjectID,
        amount_in: u64,
        _amount_out_min: u64,
        _sqrt_price_limit: u128,
        _gas_price: u64,
        sender: SuiAddress
    ) -> Result<String> {
        
        
        let mut ptb = ProgrammableTransactionBuilder::new();
        
        let amount_arg = ptb.pure(amount_in)?;
        let split_coins_result = ptb.command(sui_types::transaction::Command::SplitCoins(
            sui_types::transaction::Argument::GasCoin,
            vec![amount_arg],
        ));
        
        let pool_arg = ptb.obj(ObjectArg::SharedObject {
            id: *pool_id,
            initial_shared_version: SequenceNumber::from_u64(NBTC_POOL_SHARED_VERSION),
            mutable: true,
        })?;
        
        let nbtc_coin = ptb.programmable_move_call(
            package_id.parse()?,
            Identifier::new(module)?,
            Identifier::new(function)?,
            vec![],
            vec![pool_arg, split_coins_result]
        );
        
        let sender_arg = ptb.pure(sender)?;
        ptb.command(sui_types::transaction::Command::TransferObjects(
            vec![nbtc_coin],
            sender_arg,
        ));
        
        let pt = ptb.finish();
        
        
        
        let private_key_hex = std::env::var("MEV_PRIVATE_KEY")
            .map_err(|_| anyhow::anyhow!("MEV_PRIVATE_KEY environment variable must be set"))?;
        let keypair = sui_types::crypto::SuiKeyPair::decode(&private_key_hex)
            .map_err(|e| anyhow::anyhow!("Failed to decode private key: {}", e))?;
        let sender = SuiAddress::from(&keypair.public());
        
        
        let (gas_obj, gas_version, gas_digest) = self.find_real_gas_object_with_info(&sender).await?;
        
        let tx_data = TransactionData::new_programmable(
            sender,
            vec![(gas_obj, gas_version, gas_digest)],
            pt,
            GAS_BUDGET,
            GAS_PRICE,
        );
        
        
        
        use sui_types::quorum_driver_types::ExecuteTransactionRequestType;
        use sui_types::crypto::Signature;
        use sui_types::transaction::Transaction;
        
        use shared_crypto::intent::{Intent, IntentMessage};
        
        let intent = Intent::sui_transaction();
        let intent_msg = IntentMessage::new(intent, tx_data.clone());
        
        let signature = Signature::new_secure(&intent_msg, &keypair);
        
        let signed_transaction = Transaction::from_data(tx_data, vec![signature]);
        let start_time = std::time::Instant::now();
        
        match self.sui_client
            .quorum_driver_api()
            .execute_transaction_block(
                signed_transaction,
                sui_json_rpc_types::SuiTransactionBlockResponseOptions::full_content(),
                Some(ExecuteTransactionRequestType::WaitForLocalExecution),
            )
            .await
            
        {
            Ok(response) => {
                
                if let Some(effects) = &response.effects {
                    match effects.status() {
                        sui_json_rpc_types::SuiExecutionStatus::Success => {
                            println!("Transaction executed: {}", response.digest);
                            return Ok(response.digest.to_string());
                        }
                        sui_json_rpc_types::SuiExecutionStatus::Failure { error } => {
                            return Err(anyhow::anyhow!("Transaction failed: {}", error));
                        }
                    }
                } else {
                    return Err(anyhow::anyhow!("No transaction effects"));
                }
            }
            Err(e) => {
                let _elapsed = start_time.elapsed();
                
                if e.to_string().contains("504") {
                }
                
                return Err(anyhow::anyhow!("Transaction execution failed: {}", e));
            }
        }
    }

    async fn execute_sandwich_transactions(
        &self,
        pool_id: &ObjectID,
        front_amount: u64,
        _target_amount: u64,
        base_gas_price: u64
    ) -> Result<(String, String)> {
        let front_digest = self.build_and_execute_swap_transaction(
            NBTC_SWAP_PACKAGE_ID,
            NBTC_MODULE,
            NBTC_BUY_FUNCTION,
            pool_id,
            front_amount,
            0,
            u128::MAX,
            base_gas_price + SANDWICH_GAS_PRICE_BUMP,
            self.sender
        ).await?;
        
        
        self.wait_for_transaction_completion().await?;
        
        let back_digest = self.build_and_execute_swap_transaction(
            NBTC_SWAP_PACKAGE_ID,
            NBTC_MODULE,
            NBTC_SELL_FUNCTION,
            pool_id,
            front_amount,
            0,
            u128::MAX,
            base_gas_price,
            self.sender
        ).await?;
        
        
        Ok((front_digest, back_digest))
    }

    async fn wait_for_transaction_completion(&self) -> Result<()> {
        let latest_checkpoint = self.sui_client
            .read_api()
            .get_latest_checkpoint_sequence_number()
            .await?;
        
        
        for _i in 0..10 {
            tokio::time::sleep(tokio::time::Duration::from_millis(500)).await;
            
            let current_checkpoint = self.sui_client
                .read_api()
                .get_latest_checkpoint_sequence_number()
                .await?;
                
            if current_checkpoint > latest_checkpoint {
                return Ok(());
            }
            
        }
        
        Ok(())
    }


    async fn find_real_gas_object_with_info(&self, address: &SuiAddress) -> Result<(ObjectID, SequenceNumber, ObjectDigest)> {
        
        let coins = self.sui_client
            .coin_read_api()
            .get_coins(*address, Some("0x2::sui::SUI".to_string()), None, None)
            .await?;
        
        if let Some(coin) = coins.data.first() {
            let coin_id = coin.coin_object_id;
            
            let obj_response = self.sui_client
                .read_api()
                .get_object_with_options(
                    coin_id,
                    sui_json_rpc_types::SuiObjectDataOptions::full_content(),
                )
                .await?;
                
            if let Some(obj_data) = obj_response.data {
                let version = obj_data.version;
                let digest = obj_data.digest;
                Ok((coin_id, version, digest))
            } else {
                return Err(anyhow::anyhow!("Failed to get coin object data"));
            }
        } else {
            return Err(anyhow::anyhow!("No SUI coins found for address: {}", address));
        }
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    dotenv::dotenv().ok();    
    tracing_subscriber::fmt()
        .init();

    let rpc_url = SUI_RPC_URL;
    
    let profit_threshold = std::env::var("MEV_PROFIT_THRESHOLD")
        .unwrap_or_else(|_| "1".to_string())
        .parse::<u64>()
        .unwrap_or(1);
    
    let max_gas_price = std::env::var("MEV_MAX_GAS_PRICE")
        .unwrap_or_else(|_| "25000".to_string())
        .parse::<u64>()
        .unwrap_or(25_000);

    let private_key_str = std::env::var("MEV_PRIVATE_KEY")
        .expect("MEV_PRIVATE_KEY must be set in .env file");
    let keypair = sui_types::crypto::SuiKeyPair::decode(&private_key_str)
        .map_err(|e| anyhow::anyhow!("{}", e))?;
    let sender: SuiAddress = (&keypair.public()).into();

    let mut mev_bot = CetusMEVBot::new(
        rpc_url,
        profit_threshold,
        max_gas_price,
        sender,
    ).await?;

    let monitoring_future = mev_bot.monitor_realtime_transactions();
    
    let monitoring_duration = std::env::var("MEV_MONITORING_DURATION_SECS")
        .unwrap_or_else(|_| "3600".to_string())
        .parse::<u64>()
        .unwrap_or(3600);

    match timeout(Duration::from_secs(monitoring_duration), monitoring_future).await {
        Ok(result) => {
            if let Err(_e) = result {
            }
        }
        Err(_) => {
        }
    }

    // Test mode
    let force_test = std::env::var("MEV_FORCE_TEST")
        .unwrap_or_else(|_| "false".to_string())
        .parse::<bool>()
        .unwrap_or(false);

    if force_test {
        println!("🧪 Force test mode - creating fake MEV opportunity");
        
        let fake_pending_tx = PendingTransaction {
            digest: TransactionDigest::random().to_string(),
            gas_price: 1000,
            timestamp: Utc::now(),
            swap_info: Some(CetusSwapInfo {
                pool_id: NBTC_POOL_ID.parse()?,
                amount_in: 100_000_000,
                amount_out_min: 95_000_000,
                is_a_to_b: true,
                sqrt_price_limit: u128::MAX,
            }),
        };
        
        if let Some(opportunity) = mev_bot.analyze_pending_transaction(&fake_pending_tx).await? {
            mev_bot.opportunities_found += 1;
            
            match mev_bot.execute_mev_immediately(&opportunity).await {
                Ok(_) => {
                    mev_bot.opportunities_executed += 1;
                    println!("✅ Test MEV execution completed");
                }
                Err(e) => println!("❌ Test MEV execution failed: {}", e),
            }
        } else {
            println!("❌ No MEV opportunity found from test transaction");
        }
        return Ok(());
    }

    Ok(())
}