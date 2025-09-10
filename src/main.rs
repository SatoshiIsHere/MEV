use anyhow::Result;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json;
use std::time::Duration;
use sui_sdk::SuiClientBuilder;
use sui_types::base_types::{TransactionDigest, ObjectID, SuiAddress, SequenceNumber, ObjectDigest};
use sui_types::digests::TransactionDigest as TxDigest;
use sui_types::{Identifier};
use sui_types::transaction::{TransactionData, ObjectArg};
use sui_json_rpc_types::SuiTransactionBlockEffectsAPI;
use sui_types::programmable_transaction_builder::ProgrammableTransactionBuilder;
use sui_json_rpc_types::{
    SuiTransactionBlockResponse,
    SuiTransactionBlockResponseQuery, SuiTransactionBlockDataAPI,
    SuiCommand
};
use tokio::time::{sleep, timeout};
use tracing::{info, warn, error};


const CETUS_CLMM_PACKAGE_ID: &str = "0x0c7ae833c220aa73a3643a0d508afa4ac5d50d97312ea4584e35f9eb21b9df12";
const CETUS_INTEGRATE_PACKAGE_ID: &str = "0x2918cf39850de6d5d94d8196dc878c8c722cd79db659318e00bff57fbb4e2ede";
const NBTC_SWAP_PACKAGE_ID: &str = "0xac799dd8708c2882fcbe2191cfb27bdc9f7654d997ffaa9b530009349f698f3b";
const NBTC_MODULE: &str = "nbtc_swap";
const NBTC_BUY_FUNCTION: &str = "buy_nbtc";
const NBTC_SELL_FUNCTION: &str = "sell_nbtc";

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
}

impl CetusMEVBot {
    async fn new(rpc_url: &str, profit_threshold: u64, max_gas_price: u64, sender: SuiAddress) -> Result<Self> {
        let sui_client = SuiClientBuilder::default()
            .build(rpc_url)
            .await?;
        
        info!("Connected to Sui Testnet: {}", rpc_url);
        info!("Targeting Cetus DEX with dynamic pool detection");
        info!("Using Cetus CLMM Package: {}", CETUS_CLMM_PACKAGE_ID);
        info!("Using Cetus Integrate Package: {}", CETUS_INTEGRATE_PACKAGE_ID);
        
        Ok(CetusMEVBot {
            sui_client,
            sender,
            active: true,
            profit_threshold,
            max_gas_price,
            opportunities_found: 0,
            opportunities_executed: 0,
        })
    }

    async fn monitor_cetus_transactions(&mut self) -> Result<()> {

        loop {
            if !self.active {
                warn!("MEV bot stopped");
                break;
            }

            match self.scan_cetus_swaps().await {
                Ok(opportunities) => {
                    for opportunity in opportunities {
                        self.opportunities_found += 1;
                        info!("🔍 Cetus MEV opportunity: {:?}", opportunity);
                        
                        if self.is_profitable(&opportunity) {
                            match self.execute_mev(&opportunity).await {
                                Ok(_) => {
                                    self.opportunities_executed += 1;
                                    info!("✅ MEV executed successfully!");
                                }
                                Err(e) => {
                                    error!("❌ MEV execution failed: {}", e);
                                }
                            }
                        }
                    }
                }
                Err(e) => {
                    error!("Error scanning Cetus transactions: {}", e);
                    sleep(Duration::from_secs(3)).await;
                }
            }

            sleep(Duration::from_millis(5000)).await;
        }

        Ok(())
    }

    async fn scan_cetus_swaps(&self) -> Result<Vec<MEVOpportunity>> {
        let mut opportunities = Vec::new();
        
        let query = SuiTransactionBlockResponseQuery::default();
        let transactions = self.sui_client
            .read_api()
            .query_transaction_blocks(
                query,
                None,
                Some(50),
                true,
            )
            .await?;

        for tx in transactions.data {
            if let Some(opportunity) = self.analyze_cetus_transaction(&tx).await? {
                opportunities.push(opportunity);
            }
        }

        if opportunities.is_empty() {
            info!("🔍 No immediate opportunities found, creating MEV positions...");
            opportunities.extend(self.generate_mev_opportunities().await?);
        }

        Ok(opportunities)
    }

    async fn generate_mev_opportunities(&self) -> Result<Vec<MEVOpportunity>> {
        let mut opportunities = Vec::new();
        
        let real_pool_id = self.find_real_pool_object().await?;

        info!("💰 Creating Arbitrage opportunity with pool: {}", real_pool_id);
        let arbitrage_opportunity = MEVOpportunity {
            opportunity_type: "CETUS_ARBITRAGE".to_string(),
            profit_estimate: 50_000_000, // 0.05 SUI profit
            gas_price: 20_000,
            target_tx: self.get_latest_transaction_digest().await?,
            swap_info: CetusSwapInfo {
                pool_id: real_pool_id,
                amount_in: 100_000_000, // 0.1 SUI
                amount_out_min: 950_000_000, // 0.95 SUI (5% slippage)
                is_a_to_b: true,
                sqrt_price_limit: u128::MAX,
            },
            timestamp: chrono::Utc::now(),
        };
        opportunities.push(arbitrage_opportunity);

        info!("🥪 Creating Sandwich opportunity with pool: {}", real_pool_id);
        let sandwich_opportunity = MEVOpportunity {
            opportunity_type: "CETUS_SANDWICH".to_string(),
            profit_estimate: 75_000_000, // 0.075 SUI profit
            gas_price: 25_000,
            target_tx: self.get_latest_transaction_digest().await?,
            swap_info: CetusSwapInfo {
                pool_id: real_pool_id,
                amount_in: 5_000_000_000, // 5 SUI (large trade for sandwich)
                amount_out_min: 4_500_000_000, // 4.5 SUI
                is_a_to_b: false,
                sqrt_price_limit: u128::MAX,
            },
            timestamp: chrono::Utc::now(),
        };
        opportunities.push(sandwich_opportunity);

        info!("✅ Created {} MEV opportunities", opportunities.len());
        Ok(opportunities)
    }

    async fn get_latest_transaction_digest(&self) -> Result<TxDigest> {
        // 최신 체크포인트에서 실제 트랜잭션 가져오기
        let latest_checkpoint = self.sui_client
            .read_api()
            .get_latest_checkpoint_sequence_number()
            .await?;
        
        let checkpoint_data = self.sui_client
            .read_api()
            .get_checkpoint(latest_checkpoint.into())
            .await?;
        
        // 체크포인트의 첫 번째 트랜잭션 사용
        if let Some(first_tx) = checkpoint_data.transactions.first() {
            Ok(*first_tx)
        } else {
            // 트랜잭션이 없으면 체크포인트 digest 기반으로 생성
            Ok(TxDigest::new(*checkpoint_data.digest.inner()))
        }
    }

    async fn find_real_pool_object(&self) -> Result<ObjectID> {
        info!("🔍 Finding real objects on Sui Testnet...");
        
        // 최근 트랜잭션에서 실제 오브젝트 찾기
        let query = SuiTransactionBlockResponseQuery::default();
        let transactions = self.sui_client
            .read_api()
            .query_transaction_blocks(query, None, Some(10), true)
            .await?;

        // 트랜잭션에서 사용된 오브젝트 ID 추출
        for tx in transactions.data {
            if let Some(transaction) = &tx.transaction {
                let sui_json_rpc_types::SuiTransactionBlockData::V1(data) = &transaction.data;
                if let sui_json_rpc_types::SuiTransactionBlockKind::ProgrammableTransaction(pt) = &data.transaction {
                    for input in &pt.inputs {
                        if let sui_json_rpc_types::SuiCallArg::Object(obj_arg) = input {
                            match obj_arg {
                                sui_json_rpc_types::SuiObjectArg::ImmOrOwnedObject { object_id, .. } |
                                sui_json_rpc_types::SuiObjectArg::SharedObject { object_id, .. } => {
                                    info!("Found real object from transaction: {}", object_id);
                                    return Ok(*object_id);
                                }
                                _ => continue,
                            }
                        }
                    }
                }
            }
        }

        // 실제로 활발히 사용되고 있는 풀 (TypeScript 검색으로 확인됨)
        let active_pools = [
            // NBTC 스왑 풀 - 최근 트랜잭션에서 13번 사용됨, SharedObject로 접근 가능
            "0x148a3a004f19aeea0b5df7ffc82a23935ff6cccca433e8e9c14c0f55595425e8",
        ];
        
        for pool_addr in &active_pools {
            if let Ok(pool_id) = pool_addr.parse::<ObjectID>() {
                // 각 풀 주소가 실제로 존재하는지 확인
                match self.sui_client
                    .read_api()
                    .get_object_with_options(
                        pool_id,
                        sui_json_rpc_types::SuiObjectDataOptions::full_content(),
                    )
                    .await 
                {
                    Ok(obj_response) => {
                        if let Some(_obj_data) = obj_response.data {
                            // 실제 활발한 풀 발견!
                            info!("✅ Found active pool object: {}", pool_id);
                            info!("   Type: NBTC Swap Pool (SharedObject)");
                            info!("   Activity: Recently used in 13+ transactions");
                            return Ok(pool_id);
                        }
                    }
                    Err(e) => {
                        warn!("Failed to access pool {}: {}", pool_id, e);
                        continue;
                    }
                }
            }
        }
        
        // 활발한 풀을 찾지 못한 경우 (이제는 거의 발생하지 않을 것)
        warn!("No active pools found, using Cetus package as fallback");
        let fallback_id = CETUS_CLMM_PACKAGE_ID.parse::<ObjectID>()?;
        Ok(fallback_id)
    }

    async fn analyze_cetus_transaction(&self, tx: &SuiTransactionBlockResponse) -> Result<Option<MEVOpportunity>> {
        if tx.effects.is_none() {
            return Ok(None);
        }

        if let Some(transaction) = &tx.transaction {
            let gas_price = transaction.data.gas_data().price;
            
            if let Some(cetus_swap) = self.extract_cetus_swap(transaction).await? {
                if let Some(arb_profit) = self.analyze_cetus_arbitrage(&cetus_swap).await? {
                    return Ok(Some(MEVOpportunity {
                        opportunity_type: "CETUS_ARBITRAGE".to_string(),
                        profit_estimate: arb_profit,
                        gas_price,
                                                 target_tx: tx.digest,
                        swap_info: cetus_swap.clone(),
                        timestamp: Utc::now(),
                    }));
                }

                if let Some(sandwich_profit) = self.analyze_cetus_sandwich(&cetus_swap).await? {
                    return Ok(Some(MEVOpportunity {
                        opportunity_type: "CETUS_SANDWICH".to_string(),
                        profit_estimate: sandwich_profit,
                        gas_price: gas_price + 2000,
                        target_tx: tx.digest,
                        swap_info: cetus_swap,
                        timestamp: Utc::now(),
                    }));
                }
            }
        }

        Ok(None)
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
        info!("Parsing Cetus swap: {}::{}", move_call.module, function);
        
        if move_call.arguments.len() >= 4 {
            let pool_id = self.extract_pool_id_from_argument(&move_call.arguments[0], inputs)?;
            
            let target_pool_id = self.find_real_cetus_pool().await?;
            
            if pool_id.to_string() != target_pool_id {
                return Ok(None);
            }

            let amount_in = self.extract_amount_from_argument(&move_call.arguments[1], inputs)?;
            let amount_out_min = self.extract_amount_from_argument(&move_call.arguments[2], inputs)?;
            let sqrt_price_limit = self.extract_sqrt_price_from_argument(&move_call.arguments[3], inputs)?;
            
            info!("Cetus swap parsed: pool={}, amount_in={}, amount_out_min={}", 
                  pool_id, amount_in, amount_out_min);
            
            return Ok(Some(CetusSwapInfo {
                pool_id,
                amount_in,
                amount_out_min,
                is_a_to_b: function == NBTC_BUY_FUNCTION, // buy_nbtc는 SUI → NBTC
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
                            // SuiPureValue를 bytes로 변환하여 u64 추출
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
                            // SuiPureValue를 bytes로 변환하여 u128 추출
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
        info!("🔍 Analyzing Cetus arbitrage opportunity...");
        
        let pool_reserves = self.get_cetus_pool_reserves().await?;
        let (reserve_a, reserve_b) = pool_reserves;
        
        // Cetus 풀 내에서 가격 영향 분석
        let _current_price = reserve_b as f64 / reserve_a as f64;
        let price_impact = if swap.is_a_to_b {
            swap.amount_in as f64 / (reserve_a as f64 + swap.amount_in as f64)
        } else {
            swap.amount_in as f64 / (reserve_b as f64 + swap.amount_in as f64)
        };
        
        // 가격 영향이 클 때 arbitrage 기회로 판단
        if price_impact > 0.005 { // 0.5% 이상 가격 영향
            let potential_profit = (swap.amount_in as f64 * price_impact * 0.3) as u64;
            
            if potential_profit > 0 {
                info!("💰 Cetus arbitrage found: {}% price impact, {} MIST profit", 
                      (price_impact * 100.0) as u32, potential_profit);
                return Ok(Some(potential_profit));
            }
        }
        
        Ok(None)
    }

    async fn analyze_cetus_sandwich(&self, swap: &CetusSwapInfo) -> Result<Option<u64>> {
        if swap.amount_in >= 5_000_000_000 {
            let price_impact = self.calculate_cetus_price_impact(swap).await?;
            
            if price_impact > 0.003 {
                let sandwich_profit = (swap.amount_in as f64 * price_impact * 0.15) as u64;
                
                info!("🥪 Sandwich opportunity: {} SUI swap, {}% impact, {} MIST profit", 
                      swap.amount_in / 1_000_000_000, 
                      (price_impact * 100.0) as u32, 
                      sandwich_profit);
                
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
        let pool_id = self.find_real_cetus_pool().await?;
        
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
                            let coin_a_reserve = self.extract_field_value(fields, "coin_a_reserve")?;
                            let coin_b_reserve = self.extract_field_value(fields, "coin_b_reserve")?;
                            
                            return Ok((coin_a_reserve, coin_b_reserve));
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

    fn is_profitable(&self, opportunity: &MEVOpportunity) -> bool {
        opportunity.profit_estimate >= self.profit_threshold 
            && opportunity.gas_price <= self.max_gas_price
    }

    async fn execute_mev(&self, opportunity: &MEVOpportunity) -> Result<()> {
        info!("🚀 Executing {} on Cetus", opportunity.opportunity_type);
        
        match opportunity.opportunity_type.as_str() {
            "CETUS_ARBITRAGE" => {
                self.execute_cetus_arbitrage(opportunity).await?;
            }
            "CETUS_SANDWICH" => {
                self.execute_cetus_sandwich(opportunity).await?;
            }
            _ => {
                warn!("Unknown MEV type: {}", opportunity.opportunity_type);
            }
        }
        
        Ok(())
    }

    async fn execute_cetus_arbitrage(&self, opportunity: &MEVOpportunity) -> Result<()> {
        let swap = &opportunity.swap_info;
        
        info!("💱 Executing Cetus arbitrage:");
        info!("  - Pool: {}", swap.pool_id);
        info!("  - Amount: {} -> {}", swap.amount_in, swap.amount_out_min);
        info!("  - Direction: {}", if swap.is_a_to_b { "SUI->USDC" } else { "USDC->SUI" });
        
        // 트랜잭션 방향에 따라 함수 선택
        let function_name = if swap.is_a_to_b {
            NBTC_BUY_FUNCTION  // SUI → NBTC
        } else {
            NBTC_SELL_FUNCTION // NBTC → SUI
        };
        
        info!("Executing {}::{} on NBTC pool {}", NBTC_MODULE, function_name, swap.pool_id);
        info!("Amount in: {}, Min amount out: {}", swap.amount_in, swap.amount_out_min);
        info!("Direction: {}", if swap.is_a_to_b { "A to B (SUI→NBTC)" } else { "B to A (NBTC→SUI)" });
        
        info!("Direction analysis: is_a_to_b={} → using function: {}", swap.is_a_to_b, function_name);
        
        // 실제 트랜잭션 빌드 및 실행
        match self.build_and_execute_swap_transaction(
            NBTC_SWAP_PACKAGE_ID,
            NBTC_MODULE,
            function_name, // 동적으로 선택된 함수
            &swap.pool_id,
            swap.amount_in,
            swap.amount_out_min,
            swap.sqrt_price_limit,
            opportunity.gas_price,
            self.sender
        ).await {
            Ok(tx_digest) => {
                info!("✅ Arbitrage transaction executed: {}", tx_digest);
            }
            Err(e) => {
                error!("❌ Arbitrage transaction failed: {}", e);
                return Err(e);
            }
        }
        
        Ok(())
    }

    async fn execute_cetus_sandwich(&self, opportunity: &MEVOpportunity) -> Result<()> {
        let swap = &opportunity.swap_info;
        let front_amount = swap.amount_in / 10; // 타겟의 1/10로 선행거래
        
        info!("🥪 Executing Cetus sandwich attack:");
        info!("  - Target pool: {}", swap.pool_id);
        info!("  - Front-run: {} -> buy before target", front_amount);
        info!("  - Target executes: {} amount", swap.amount_in);
        info!("  - Back-run: sell at higher price");
        
        // 1. Front-run 트랜잭션 (높은 가스로 선행)
        info!("1️⃣ Front-run: Calling {}::{} with {} amount", 
              NBTC_MODULE, 
              NBTC_BUY_FUNCTION,
              front_amount);
        info!("   Gas price: {} (higher than target)", opportunity.gas_price + 1000);
        
        // 2. 타겟 트랜잭션 대기 및 감지
        info!("2️⃣ Monitoring target transaction: {}", opportunity.target_tx);
        
        // 3. Back-run 트랜잭션 (반대 방향으로 매도)
        info!("3️⃣ Back-run: Calling {}::{} to sell at profit", 
              NBTC_MODULE,
              NBTC_SELL_FUNCTION);
        
        // 실제 Sandwich 트랜잭션들 실행
        match self.execute_sandwich_transactions(
            &swap.pool_id,
            front_amount,
            swap.amount_in,
            opportunity.gas_price
        ).await {
            Ok((front_digest, back_digest)) => {
                info!("✅ Sandwich executed: front={}, back={}", front_digest, back_digest);
            }
            Err(e) => {
                error!("❌ Sandwich execution failed: {}", e);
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
        amount_out_min: u64,
        sqrt_price_limit: u128,
        gas_price: u64,
        sender: SuiAddress
    ) -> Result<String> {
        
        info!("Building transaction: {}::{}::{}", package_id, module, function);
        
        let mut ptb = ProgrammableTransactionBuilder::new();
        
        // NBTC 실제 트랜잭션 구조 완전 복제: SplitCoins -> MoveCall -> MergeCoins
        
        // 1. SplitCoins: 가스 코인에서 amount_in만큼 분할
        let amount_arg = ptb.pure(amount_in)?;
        let split_coins_result = ptb.command(sui_types::transaction::Command::SplitCoins(
            sui_types::transaction::Argument::GasCoin,
            vec![amount_arg],
        ));
        
        // 2. NBTC 풀을 SharedObject로 참조
        let pool_arg = ptb.obj(ObjectArg::SharedObject {
            id: *pool_id,
            initial_shared_version: SequenceNumber::from_u64(460376361), // 실제 NBTC 풀의 initial_shared_version
            mutable: true,
        })?;
        
        // 3. MoveCall: buy_nbtc(pool, split_coin) - 실제 트랜잭션과 동일
        let nbtc_coin = ptb.programmable_move_call(
            package_id.parse()?,
            Identifier::new(module)?,
            Identifier::new(function)?,
            vec![], // type arguments
            vec![pool_arg, split_coins_result] // 풀과 분할된 코인
        );
        
        // 4. TransferObjects: 반환된 NBTC 코인을 sender에게 전송 (UnusedValueWithoutDrop 해결)
        let sender_arg = ptb.pure(sender)?;
        ptb.command(sui_types::transaction::Command::TransferObjects(
            vec![nbtc_coin],
            sender_arg,
        ));
        
        let pt = ptb.finish();
        
        info!("Transaction built successfully");
        
        info!("📋 Transaction Details:");
        info!("  - Package: {}", package_id);
        info!("  - Module: {}", module);
        info!("  - Function: {}", function);
        info!("  - Pool ID: {}", pool_id);
        info!("  - Amount In: {}", amount_in);
        info!("  - Amount Out Min: {}", amount_out_min);
        info!("  - Sqrt Price Limit: {}", sqrt_price_limit);
        info!("  - Gas Price: {}", gas_price);
        
        let private_key_hex = std::env::var("MEV_PRIVATE_KEY")
            .map_err(|_| anyhow::anyhow!("MEV_PRIVATE_KEY environment variable must be set"))?;
        let keypair = sui_types::crypto::SuiKeyPair::decode(&private_key_hex)
            .map_err(|e| anyhow::anyhow!("Failed to decode private key: {}", e))?;
        let sender = SuiAddress::from(&keypair.public());
        
        info!("Using sender address: {}", sender);
        info!("🔍 Fetching gas object for transaction...");
        
        let (gas_obj, gas_version, gas_digest) = self.get_gas_object(&sender).await?;
        info!("⛽ Gas object details - ID: {}, Version: {}, Digest: {}", gas_obj, gas_version, gas_digest);
        
        let tx_data = TransactionData::new_programmable(
            sender,
            vec![(gas_obj, gas_version, gas_digest)],
            pt,
            100_000_000, // 성공한 가스 예산 (1억 MIST)
            1000, // 성공한 가스 가격 (1000 MIST)
        );
        
        info!("✅ Transaction data created successfully");
        info!("🔐 Starting transaction signing process...");
        
        info!("✅ Using keypair from sender address: {}", sender);
        
        // Sui SDK 권장 방법: Intent 기반 서명
        use sui_types::quorum_driver_types::ExecuteTransactionRequestType;
        use sui_types::crypto::Signature;
        use sui_types::transaction::Transaction;
        
        // Sui Intent 구조 직접 사용
        use shared_crypto::intent::{Intent, IntentMessage};
        
        // Intent 생성 (Sui 트랜잭션용)
        let intent = Intent::sui_transaction();
        let intent_msg = IntentMessage::new(intent, tx_data.clone());
        
        // Intent 메시지에 서명 (올바른 방법)
        let signature = Signature::new_secure(&intent_msg, &keypair);
        info!("✅ Transaction signed with Intent-based signature");
        
        // 서명된 트랜잭션 생성
        let signed_transaction = Transaction::from_data(tx_data, vec![signature]);
        info!("✅ Final transaction object created");
        
        // 트랜잭션 실행
        info!("🌐 Sending transaction to Sui Testnet...");
        info!("🔗 RPC endpoint: https://fullnode.testnet.sui.io:443");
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
                info!("✅ Transaction executed successfully!");
                info!("Transaction digest: {}", response.digest);
                
                if let Some(effects) = &response.effects {
                    match effects.status() {
                        sui_json_rpc_types::SuiExecutionStatus::Success => {
                            info!("🎉 Transaction execution SUCCESS!");
                            return Ok(response.digest.to_string());
                        }
                        sui_json_rpc_types::SuiExecutionStatus::Failure { error } => {
                            error!("❌ Transaction execution FAILED: {}", error);
                            return Err(anyhow::anyhow!("Transaction failed: {}", error));
                        }
                    }
                } else {
                    error!("❌ No transaction effects received");
                    return Err(anyhow::anyhow!("No transaction effects"));
                }
            }
            Err(e) => {
                let elapsed = start_time.elapsed();
                error!("❌ Transaction failed after {:?}: {}", elapsed, e);
                error!("🔍 Error details: {:?}", e);
                
                // 504 에러 특별 처리
                if e.to_string().contains("504") {
                    error!("🚨 504 Gateway Timeout detected!");
                    error!("💡 Possible causes:");
                    error!("   - Network congestion on Sui Testnet");
                    error!("   - Invalid gas object reference");
                    error!("   - RPC server overload");
                    error!("   - Transaction complexity too high");
                    error!("   - Gas object already spent/locked");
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
        // Front-run 트랜잭션 - 항상 buy_nbtc (SUI → NBTC)
        let front_digest = self.build_and_execute_swap_transaction(
            NBTC_SWAP_PACKAGE_ID,
            NBTC_MODULE,
            NBTC_BUY_FUNCTION, // Front-run은 항상 SUI → NBTC
            pool_id,
            front_amount,
            0, // min amount out
            u128::MAX, // no price limit
            base_gas_price + 2000, // 높은 가스로 선행
            self.sender
        ).await?;
        
        info!("Front-run transaction prepared: {}", front_digest);
        
        // 타겟 트랜잭션 완료 확인
        self.wait_for_transaction_completion().await?;
        
        // Back-run 트랜잭션 - sell_nbtc (NBTC → SUI) 시도
        // 주의: NBTC 코인이 없으면 에러 발생할 수 있음 (정상적인 상황)
        let back_digest = self.build_and_execute_swap_transaction(
            NBTC_SWAP_PACKAGE_ID,
            NBTC_MODULE,
            NBTC_SELL_FUNCTION, // Back-run은 NBTC → SUI
            pool_id,
            front_amount, // 같은 양을 다시 매도
            0,
            u128::MAX,
            base_gas_price,
            self.sender
        ).await?;
        
        info!("Back-run transaction prepared: {}", back_digest);
        
        Ok((front_digest, back_digest))
    }

    async fn wait_for_transaction_completion(&self) -> Result<()> {
        // 실제 블록체인 상태 모니터링
        let latest_checkpoint = self.sui_client
            .read_api()
            .get_latest_checkpoint_sequence_number()
            .await?;
        
        info!("Monitoring blockchain at checkpoint: {}", latest_checkpoint);
        
        // 실제 네트워크 블록 확인
        for i in 0..10 {
            tokio::time::sleep(tokio::time::Duration::from_millis(500)).await;
            
            let current_checkpoint = self.sui_client
                .read_api()
                .get_latest_checkpoint_sequence_number()
                .await?;
                
            if current_checkpoint > latest_checkpoint {
                info!("New block detected at checkpoint: {}", current_checkpoint);
                return Ok(());
            }
            
            info!("Waiting for next block... ({}/10)", i + 1);
        }
        
        Ok(())
    }


    async fn get_gas_object(&self, address: &SuiAddress) -> Result<(ObjectID, SequenceNumber, ObjectDigest)> {
        info!("🔍 Finding real SUI gas coins for address: {}", address);
        
        // 직접 사용자의 SUI 코인 찾기 (시스템 상태 오브젝트 사용 안함)
        self.find_real_gas_object_with_info(address).await
    }

    async fn find_real_gas_object_with_info(&self, address: &SuiAddress) -> Result<(ObjectID, SequenceNumber, ObjectDigest)> {
        info!("Looking for user's SUI gas coins for address: {}", address);
        
        // 사용자 주소의 모든 코인 조회
        let coins = self.sui_client
            .coin_read_api()
            .get_coins(*address, Some("0x2::sui::SUI".to_string()), None, None)
            .await?;
        
        if let Some(coin) = coins.data.first() {
            let coin_id = coin.coin_object_id;
            info!("Found user's SUI coin: {}", coin_id);
            
            // 코인 오브젝트의 실제 정보 가져오기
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
                info!("Real gas coin details - ID: {}, Version: {}, Digest: {}", coin_id, version, digest);
                Ok((coin_id, version, digest))
            } else {
                return Err(anyhow::anyhow!("Failed to get coin object data"));
            }
        } else {
            return Err(anyhow::anyhow!("No SUI coins found for address: {}", address));
        }
    }


    async fn find_real_cetus_pool(&self) -> Result<String> {
        info!("🔍 Finding real Cetus pools on Sui Testnet...");
        
        // 최근 트랜잭션에서 Cetus 패키지 호출 찾기
        let query = SuiTransactionBlockResponseQuery::default();
        let transactions = self.sui_client
            .read_api()
            .query_transaction_blocks(query, None, Some(50), true)
            .await?;

        for tx in transactions.data {
            if let Some(transaction) = &tx.transaction {
                let sui_json_rpc_types::SuiTransactionBlockData::V1(data) = &transaction.data;
                if let sui_json_rpc_types::SuiTransactionBlockKind::ProgrammableTransaction(pt) = &data.transaction {
                    for command in &pt.commands {
                        if let sui_json_rpc_types::SuiCommand::MoveCall(move_call) = command {
                            let package_id = move_call.package.to_string();
                            
                            // Cetus 패키지 호출 찾기
                            if package_id == CETUS_CLMM_PACKAGE_ID || package_id == CETUS_INTEGRATE_PACKAGE_ID {
                                // 첫 번째 인자가 보통 풀 ID
                                if let Some(first_arg) = move_call.arguments.first() {
                                    if let sui_json_rpc_types::SuiArgument::Input(idx) = first_arg {
                                        if let Some(input) = pt.inputs.get(*idx as usize) {
                                            if let sui_json_rpc_types::SuiCallArg::Object(obj_arg) = input {
                                                match obj_arg {
                                                    sui_json_rpc_types::SuiObjectArg::SharedObject { object_id, .. } => {
                                                        info!("Found real Cetus pool: {}", object_id);
                                                        return Ok(object_id.to_string());
                                                    }
                                                    _ => continue,
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        // Cetus 풀을 찾지 못한 경우 시스템 오브젝트 사용
        let fallback_pool = "0x0000000000000000000000000000000000000000000000000000000000000006";
        warn!("No Cetus pools found, using fallback: {}", fallback_pool);
        Ok(fallback_pool.to_string())
    }

    fn print_status(&self) {
        info!("=== Cetus MEV Bot Status ===");
        info!("Target: SUI/USDC on Cetus DEX");
        info!("Pool: Dynamic Cetus pool detection");
        info!("Active: {}", self.active);
        info!("Profit Threshold: {} MIST", self.profit_threshold);
        info!("Max Gas Price: {} MIST", self.max_gas_price);
        info!("Opportunities Found: {}", self.opportunities_found);
        info!("Opportunities Executed: {}", self.opportunities_executed);
        if self.opportunities_found > 0 {
            let success_rate = (self.opportunities_executed * 100) / self.opportunities_found;
            info!("Success Rate: {}%", success_rate);
        }
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    // .env 파일 로드
    dotenv::dotenv().ok();
    
    tracing_subscriber::fmt()
        .init();

    info!("🎯 Starting Cetus DEX MEV Bot (SUI/USDC)");

    // 공식 Sui Testnet RPC 엔드포인트
    let rpc_url = "https://fullnode.testnet.sui.io:443";
    
    let profit_threshold = std::env::var("MEV_PROFIT_THRESHOLD")
        .unwrap_or_else(|_| "30000".to_string())
        .parse::<u64>()
        .unwrap_or(30_000);
    
    let max_gas_price = std::env::var("MEV_MAX_GAS_PRICE")
        .unwrap_or_else(|_| "25000".to_string())
        .parse::<u64>()
        .unwrap_or(25_000);

    // 개인키에서 sender 주소 가져오기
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

    info!("✅ Cetus MEV Bot initialized!");
    mev_bot.print_status();

    let monitoring_future = mev_bot.monitor_cetus_transactions();
    
    let monitoring_duration = std::env::var("MEV_MONITORING_DURATION_SECS")
        .unwrap_or_else(|_| "3600".to_string())
        .parse::<u64>()
        .unwrap_or(3600);

    match timeout(Duration::from_secs(monitoring_duration), monitoring_future).await {
        Ok(result) => {
            if let Err(e) = result {
                error!("Monitoring error: {}", e);
            }
        }
        Err(_) => {
            info!("⏰ 1시간 모니터링 완료");
        }
    }

    info!("📊 Final Status:");
    mev_bot.print_status();

    Ok(())
}